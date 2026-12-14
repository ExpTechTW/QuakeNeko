//! The application: state + config + backend + UI state, the per-frame entry point
//! [`App::ui`], and action dispatch.
//!
//! The runtime (or a test harness) calls [`App::ui`] once per frame with egui's root
//! `Ui`. Each frame drains the backend into the reducer, applies theme/language
//! changes, dispatches keyboard shortcuts, draws the shell and runs the actions
//! that were triggered.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use qn_core::{Epoch, MagType, Nslc};
use serde::{Deserialize, Serialize};

use crate::actions::Action;
use crate::backend::{
    Backend, ConnectionStatus, DataSource, ExportFormat, FilterKind, LogLevel, TimeWindow,
};
use crate::config::{AppearanceConfig, Config, ThemeMode};
use crate::i18n::{self, Lang, tr, tr_args};
use crate::keybindings::{IS_MAC, KeyBindings};
use crate::state::AppState;
use crate::state::picking::{PickEdit, PickSettings, key_target, manual_pick, toggled_polarity};
use crate::state::workspace::{ChannelView, ViewId, ViewWindow, Workspace};
use crate::ui::{self, Pane, UiState};

/// How the app is hosted.
#[derive(Clone, Debug, Default)]
pub struct AppOptions {
    /// Where the config is saved (`None` = never save).
    pub config_path: Option<PathBuf>,
    /// Look up a CJK font among the system fonts (off in tests).
    pub system_fonts: bool,
    /// Download map tiles (off in tests).
    pub map_tiles: bool,
    /// Native file dialogs are available (off in tests).
    pub dialogs: bool,
    /// qn-waveview's wgpu renderer is installed in the egui-wgpu renderer (otherwise the
    /// waveform widgets draw egui meshes).
    pub gpu: bool,
    /// Start the network-time thread. Off in tests and in the smoke run, which must not
    /// open a socket.
    pub sync_clock: bool,
}

/// What `layout.json` holds: the dock tree and the open views.
#[derive(Serialize, Deserialize)]
pub struct SavedLayout {
    /// Dock tree.
    pub tree: egui_tiles::Tree<Pane>,
    /// Wave views and selections.
    pub workspace: Workspace,
}

/// A request for the dock, executed after the panes are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockRequest {
    /// Show and focus a pane (adding it if closed).
    Focus(Pane),
    /// Rebuild the default layout.
    Reset,
}

/// Everything except the dock tree (so panes can borrow it mutably while the tree is drawn).
pub struct Core {
    /// Domain state.
    pub state: AppState,
    /// User configuration.
    pub config: Config,
    /// Hosting options.
    pub options: AppOptions,
    /// Effective shortcuts.
    pub keys: KeyBindings,
    /// Transient UI state.
    pub ui: UiState,
    /// Dock requests for this frame.
    pub dock_requests: Vec<DockRequest>,
    /// Set when the user asked to quit.
    pub quit: bool,
    backend: Box<dyn Backend>,
    /// Wall clock. Tests replace it; otherwise it reads [`Self::net_clock`].
    clock: Arc<dyn Fn() -> Epoch + Send + Sync>,
    /// Set by [`App::with_clock`]. Keeps a test clock across a settings change.
    clock_overridden: bool,
    /// Network time. Status and, unless overridden, [`Self::now`].
    pub net_clock: Arc<qn_net::NetClock>,
    net_handle: Option<qn_net::NetClockHandle>,
    actions: Vec<Action>,
    applied: Option<(AppearanceConfig, Lang)>,
    config_dirty_since: Option<Epoch>,
    started: bool,
    /// The active source last announced to the backend.
    announced_source: Option<String>,
    /// The backend settings last sent.
    announced_settings: Option<crate::backend::BackendSettings>,
    /// The Monitor was filled because every view was empty, and may be reordered
    /// when station coordinates arrive.
    monitor_autofilled: bool,
    /// Streams found by `INFO STREAMS` before the session was connected.
    pending_streams: Vec<Nslc>,
    /// Helicorder history requests still in flight, so a gap is not asked for twice.
    heli_fetches: Vec<HeliFetch>,
    /// Wave-view archive requests still in flight.
    wave_fetches: Vec<WaveFetch>,
    /// Intervals the archive answered with nothing, so they are not requested again.
    archive_misses: Vec<ArchiveMiss>,
    /// Earliest time the next visible-window scan may run.
    wave_archive_not_before: Option<Epoch>,
}

/// One wave-view gap asked of the waveform archive.
struct WaveFetch {
    id: crate::backend::RequestId,
    nslcs: Vec<Nslc>,
    window: TimeWindow,
}

/// A window the archive has already said it does not have.
struct ArchiveMiss {
    nslc: Nslc,
    window: TimeWindow,
}

/// One helicorder gap asked of the waveform archive.
struct HeliFetch {
    id: crate::backend::RequestId,
    nslc: Nslc,
    window: TimeWindow,
}

/// The whole application.
pub struct App {
    /// State, config, backend and UI state.
    pub core: Core,
    /// Dock layout.
    pub tree: egui_tiles::Tree<Pane>,
}

impl App {
    /// Builds the app. The layout is restored from `layout.json` next to the config when present.
    pub fn new(config: Config, backend: Box<dyn Backend>, options: AppOptions) -> Self {
        let (keys, warnings) = KeyBindings::from_overrides(&config.keybindings);
        i18n::set_language(config.general.language);
        let mut state = AppState::new(config.data.retention_s);
        let saved = options.config_path.as_deref().and_then(|p| {
            let text = std::fs::read_to_string(Config::layout_path(p)).ok()?;
            serde_json::from_str::<SavedLayout>(&text)
                .map_err(|e| log::warn!("ignoring unreadable layout.json: {e}"))
                .ok()
        });
        let tree = match saved {
            Some(s) if !s.workspace.views.is_empty() => {
                state.workspace = s.workspace;
                s.tree
            }
            _ => ui::default_tree(&state.workspace),
        };
        state.workspace.migrate_views();
        let ui_state = UiState::new(&config, options.map_tiles);
        let mut core = Core {
            state,
            config,
            options,
            keys,
            ui: ui_state,
            dock_requests: Vec::new(),
            quit: false,
            backend,
            clock: Arc::new(|| 0.0),
            clock_overridden: false,
            net_clock: qn_net::NetClock::system(),
            net_handle: None,
            actions: Vec::new(),
            applied: None,
            config_dirty_since: None,
            started: false,
            announced_source: None,
            announced_settings: None,
            monitor_autofilled: false,
            pending_streams: Vec::new(),
            heli_fetches: Vec::new(),
            wave_fetches: Vec::new(),
            archive_misses: Vec::new(),
            wave_archive_not_before: None,
        };
        core.restart_clock();
        let now = core.now();
        for w in warnings {
            core.state.notify.log(LogLevel::Warn, w, now);
        }
        Self { core, tree }
    }

    /// Replaces the clock (tests).
    pub fn with_clock(mut self, clock: Arc<dyn Fn() -> Epoch + Send + Sync>) -> Self {
        self.core.clock = clock;
        self.core.clock_overridden = true;
        self
    }

    /// Draws one frame into egui's root `Ui`.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = self.core.now();
        self.core.ui.suppress_result_toasts = ui::results_on_screen(&self.core, &self.tree);
        self.core.prepare(&ctx, now);
        self.core.handle_shortcuts(&ctx);
        ui::shell(ui, &mut self.core, &mut self.tree, now);
        let actions = std::mem::take(&mut self.core.actions);
        for a in actions {
            self.core.run_action(a, now);
        }
        ui::apply_dock_requests(&mut self.core, &mut self.tree);
        self.core.finish_frame(&ctx, now);
    }

    /// The window's close button was pressed: returns whether the app may close now (otherwise a
    /// confirmation dialog is shown and the app closes itself when confirmed).
    pub fn on_close_requested(&mut self) -> bool {
        if self.core.quit {
            return true;
        }
        self.core.request_quit();
        self.core.quit
    }

    /// Whether the app should keep repainting continuously (streaming or busy).
    pub fn wants_continuous_repaint(&self) -> bool {
        let now = self.core.now();
        self.core.state.streams.is_streaming(now) || self.core.state.busy()
    }

    /// Persists the config and the layout (call on exit).
    pub fn save(&mut self) {
        let Some(path) = self.core.options.config_path.clone() else {
            return;
        };
        if let Err(e) = self.core.config.save(&path) {
            log::error!("saving config: {e:#}");
        }
        let layout = SavedLayout {
            tree: self.tree.clone(),
            workspace: self.core.state.workspace.clone(),
        };
        match serde_json::to_vec_pretty(&layout) {
            Ok(json) => {
                if let Err(e) = crate::backend::io::write_atomic(&Config::layout_path(&path), &json)
                {
                    log::error!("saving layout: {e:#}");
                }
            }
            Err(e) => log::error!("serialising layout: {e}"),
        }
    }
}

/// How many spectrogram jobs may be in flight at once.
pub const SPECTROGRAM_JOB_CAP: usize = 4;

impl Core {
    /// Current wall-clock time.
    pub fn now(&self) -> Epoch {
        (self.clock)()
    }

    /// Starts or stops the network-time thread from [`Config::time`].
    ///
    /// Does nothing to the thread when this process is not allowed to open a socket
    /// ([`AppOptions::sync_clock`]). A test clock installed with [`App::with_clock`]
    /// stays in place.
    pub fn restart_clock(&mut self) {
        self.net_handle.take();
        if self.config.time.network_time && self.options.sync_clock {
            let mins = self.config.time.sync_interval_min.clamp(1, 24 * 60);
            let handle = qn_net::NetClock::spawn_with_fallbacks(
                self.config.time.server.clone(),
                [qn_net::FALLBACK_NTP.to_string()],
                Duration::from_secs(u64::from(mins) * 60),
            );
            self.net_clock = Arc::clone(&handle.clock);
            self.net_handle = Some(handle);
        } else {
            self.net_clock = qn_net::NetClock::system();
            self.net_handle = None;
        }
        if !self.clock_overridden {
            let clock = Arc::clone(&self.net_clock);
            self.clock = Arc::new(move || clock.now());
        }
    }

    /// Measures the offset once, on a background thread, when network time is on.
    pub fn sync_clock_now(&self) {
        if !self.options.sync_clock || !self.config.time.network_time {
            return;
        }
        let clock = Arc::clone(&self.net_clock);
        let server = self.config.time.server.clone();
        let _ = std::thread::Builder::new()
            .name("qn-sntp-once".into())
            .spawn(move || {
                let _ = clock.sync_once_with_fallbacks(
                    &server,
                    &[qn_net::FALLBACK_NTP],
                    qn_net::DEFAULT_SAMPLES,
                    Duration::from_secs(3),
                );
            });
    }

    /// Sets the view type of the selected rows of the active view (every row when
    /// none is selected) and asks for a spectrogram of each new spectrogram row.
    pub fn apply_channel_view(&mut self, kind: ChannelView, now: Epoch) {
        let Some(id) = self.state.workspace.active_view else {
            return;
        };
        let selected = self.ui.wave_selection.get(&id).cloned().unwrap_or_default();
        let live_end = self.live_end(now);
        let (window, params, targets) = {
            let Some(v) = self.state.workspace.view_mut(id) else {
                return;
            };
            v.set_channel_views(&selected, kind);
            let targets = if kind == ChannelView::Spectrogram {
                if selected.is_empty() {
                    v.channels.clone()
                } else {
                    selected
                }
            } else {
                Vec::new()
            };
            (v.resolve(live_end), v.spectrogram.params(), targets)
        };
        if kind == ChannelView::Spectrogram {
            self.ui.spectrogram_params = params;
            for nslc in targets {
                self.request_spectrogram(id, nslc, window, now);
            }
        }
    }

    /// Queues an action to run at the end of the frame.
    pub fn push_action(&mut self, a: Action) {
        self.actions.push(a);
    }

    /// Sends commands to the backend.
    pub fn send(&mut self, cmds: impl IntoIterator<Item = crate::backend::Command>) {
        for c in cmds {
            self.backend.send(c);
        }
    }

    /// Computes a spectrogram for `view` and records the request as in flight.
    ///
    /// The STFT runs on half a window past each visible edge, so the column
    /// centres cover the row. The pending request keeps the visible window:
    /// refresh and coverage compare against that, not the padded extract.
    pub fn request_spectrogram(
        &mut self,
        view: ViewId,
        nslc: Nslc,
        window: TimeWindow,
        now: Epoch,
    ) {
        let key = (view, nslc.clone());
        if !self.state.spectrogram_pending.contains_key(&key)
            && self.state.spectrogram_pending.len() >= SPECTROGRAM_JOB_CAP
        {
            return;
        }
        let params = self.ui.spectrogram_params;
        let compute = crate::backend::dsp::spectrogram_compute_window(window, params.window_s);
        let cmd = self
            .state
            .cmd_spectrogram(nslc.clone(), compute, params, now);
        if let Some(id) = cmd.id() {
            self.state
                .note_spectrogram_request(view, id, nslc, window, now);
        }
        self.ui.spectrogram_requested.insert(key.clone(), now);
        self.ui.spectrogram_mismatch.remove(&key);
        self.send([cmd]);
    }

    /// Marks the config as changed (saved shortly after).
    pub fn config_changed(&mut self) {
        if self.config_dirty_since.is_none() {
            self.config_dirty_since = Some(self.now());
        }
    }

    /// The active data source.
    pub fn active_source(&self) -> DataSource {
        self.config.sources.active_source()
    }

    /// Where archived waveforms for the active source come from (the source itself, or the
    /// FDSN waveform provider for SeedLink).
    pub fn waveform_source(&self) -> Option<DataSource> {
        self.config.sources.waveforms_for(&self.active_source())
    }

    /// Whether the backend keeps filtering live packets itself.
    pub fn live_filtering(&self) -> bool {
        self.backend.live_filtering()
    }

    /// Settings for keyboard picking.
    pub fn pick_settings(&self) -> PickSettings {
        PickSettings {
            weight_bounds: self.config.picking.weight_bounds,
            default_uncertainty: self.config.picking.default_uncertainty,
        }
    }

    /// The time live views end at: the clock. Each trace stops where its samples
    /// stop, so the gap before this edge is that channel's latency.
    pub fn live_end(&self, now: Epoch) -> Epoch {
        now
    }

    /// Drains the backend, applies theme/fonts, and does start-up work.
    fn prepare(&mut self, ctx: &egui::Context, now: Epoch) {
        let lang = self.config.general.language;
        if self
            .applied
            .as_ref()
            .is_none_or(|(a, l)| *a != self.config.appearance || *l != lang)
        {
            if self.applied.as_ref().is_none_or(|(_, l)| *l != lang) {
                i18n::set_language(lang);
                if self.options.system_fonts {
                    crate::fonts::install(ctx, lang);
                } else {
                    crate::fonts::install_embedded(ctx);
                }
            }
            crate::theme::apply(ctx, &self.config.appearance);
            self.applied = Some((self.config.appearance.clone(), lang));
        }
        // Tell the backend which source is active (commands without a source go there).
        if self.announced_source.as_deref() != Some(self.config.sources.active.as_str()) {
            self.announced_source = Some(self.config.sources.active.clone());
            let source = self.active_source();
            self.backend
                .send(crate::backend::Command::SetActiveSource { source });
        }
        let settings = self.config.backend_settings();
        if self.announced_settings.as_ref() != Some(&settings) {
            self.announced_settings = Some(settings.clone());
            self.backend
                .send(crate::backend::Command::Configure(settings));
        }
        if !self.started {
            self.started = true;
            if self.config.general.auto_connect {
                self.connect_active(now);
            }
        }
        // Raise retention before replies land, or a sample that is visible but older
        // than the configured horizon is trimmed on the way in.
        self.expand_retention(now);
        let msgs = self.backend.poll();
        for m in msgs {
            let stations = match &m {
                crate::backend::Message::Stations {
                    source_name,
                    stations,
                    ..
                } => Some((source_name.clone(), stations.clone())),
                _ => None,
            };
            let connected = match &m {
                crate::backend::Message::Connection {
                    source_name,
                    status: ConnectionStatus::Connected,
                } => Some(source_name.clone()),
                _ => None,
            };
            let fetch_done = match &m {
                crate::backend::Message::Done { id } => Some((*id, false)),
                crate::backend::Message::Error { id: Some(id), .. } => Some((*id, true)),
                _ => None,
            };
            let follow = crate::state::apply_with(
                &mut self.state,
                m,
                now,
                crate::state::FoldOptions {
                    suppress_result_toasts: self.ui.suppress_result_toasts,
                },
            );
            self.send(follow);
            if let Some((name, stations)) = stations {
                self.on_station_list(&name, &stations, now);
            }
            if let Some(name) = connected {
                self.flush_pending_streams(&name, now);
            }
            if let Some((id, failed)) = fetch_done {
                self.finish_wave_fetch(id, failed, now);
            }
        }
        self.state.notify.expire(now);
        if self.wave_archive_not_before.is_none_or(|t| now + 1e-9 >= t) {
            self.backfill_views(now);
        }
    }

    fn finish_frame(&mut self, ctx: &egui::Context, now: Epoch) {
        if let Some(since) = self.config_dirty_since
            && now - since > 1.5
        {
            self.config_dirty_since = None;
            if let Some(path) = &self.options.config_path
                && let Err(e) = self.config.save(path)
            {
                self.state.notify.toast(
                    LogLevel::Error,
                    format!("{}: {e:#}", tr("toast.config_save_failed")),
                    now,
                );
            }
        }
        if self.state.streams.is_streaming(now) || self.state.busy() {
            let fps = self.config.performance.max_fps.max(1) as f64;
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(1.0 / fps));
        } else {
            // Keep the status-bar clocks ticking.
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        if self.quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Turns key presses into actions (bare-key shortcuts never fire while typing).
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.ui.capture_chord.is_some() {
            return; // the keybinding editor is listening
        }
        let typing = ctx.egui_wants_keyboard_input();
        let events: Vec<(egui::Modifiers, egui::Key)> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*modifiers, *key)),
                    _ => None,
                })
                .collect()
        });
        for (mods, key) in events {
            let actions = self.keys.lookup(mods, key, IS_MAC);
            let Some(&action) = actions.first() else {
                continue;
            };
            let chord = crate::keybindings::KeyChord::from_event(mods, key, IS_MAC);
            if typing && chord.is_bare() {
                continue;
            }
            if self.ui.palette.open && action != Action::OpenPalette {
                continue; // the palette handles its own keys
            }
            if action.is_widget_pick()
                && (self.keys.handled_by_widget(action, &chord) || self.ui.hover_view.is_none())
            {
                // Plain picking keys go to the wave views' picking state machine (qn-waveview's
                // PickController); other picking chords need the pointer over a trace.
                continue;
            }
            ctx.input_mut(|i| i.consume_key(mods, key));
            self.push_action(action);
        }
    }

    /// A "show panel" action in the clean layout: tools open in the drawer, views on the
    /// canvas. Show event focuses the inspector when an event exists.
    fn show_clean(&mut self, action: Action, now: Epoch) {
        use crate::config::{CanvasView, Drawer, WorkspaceMode};
        if action == Action::ShowEvent {
            if ui::clean::has_event(self) {
                ui::clean::set_mode(self, WorkspaceMode::Analyze, now);
                if self.config.layout.canvas != CanvasView::Waves {
                    self.config.layout.canvas = CanvasView::Waves;
                    self.config_changed();
                }
            }
            return;
        }
        let drawer = match action {
            Action::ShowSources => Some(Drawer::Sources),
            Action::ShowCatalog => Some(Drawer::Catalog),
            Action::ShowLog => Some(Drawer::Log),
            _ => None,
        };
        if let Some(d) = drawer {
            ui::clean::set_drawer(self, Some(d));
            return;
        }
        let canvas = match action {
            Action::ShowHelicorder => CanvasView::Helicorder,
            Action::ShowMap => CanvasView::Map,
            _ => CanvasView::Waves,
        };
        if self.config.layout.canvas != canvas {
            self.config.layout.canvas = canvas;
            self.config_changed();
        }
    }

    /// Disconnects every source other than `keep`. Waveform buffers and the station
    /// list are kept; channels from another source are labelled with its name.
    pub fn disconnect_other_sources(&mut self, keep: &str, now: Epoch) {
        let names: Vec<String> = self
            .state
            .connections
            .iter()
            .filter(|(name, status)| {
                name.as_str() != keep && !matches!(status, ConnectionStatus::Disconnected)
            })
            .map(|(name, _)| name.clone())
            .collect();
        let cmds: Vec<_> = names
            .iter()
            .map(|name| self.state.cmd_disconnect(name, now))
            .collect();
        if !cmds.is_empty() {
            self.send(cmds);
        }
    }

    /// Connects to the active source. SeedLink streams the channels already open.
    /// An empty workspace on the Taiwan source subscribes to the broadband fallback
    /// (then `INFO STREAMS` and FDSN station metadata) and shows BHZ, north to south
    /// once coordinates arrive. Any other connection is dropped first.
    pub fn connect_active(&mut self, now: Epoch) {
        let source = self.active_source();
        self.disconnect_other_sources(source.name(), now);
        self.monitor_autofilled = false;
        self.pending_streams.clear();
        if source.is_realtime() {
            let open: Vec<Nslc> = self
                .state
                .workspace
                .views
                .iter()
                .flat_map(|v| v.channels.clone())
                .collect();
            let taiwan = crate::backend::is_taiwan_seedlink(&source);
            let streams = if open.is_empty() && taiwan {
                self.autofill_taiwan()
            } else if open.is_empty() {
                self.state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.nothing_to_stream"), now);
                return;
            } else {
                open.clone()
            };
            let cmd = self.state.cmd_connect(source.clone(), streams.clone(), now);
            self.send([cmd]);
            self.backfill(&source, streams, now);
            if taiwan {
                // Then ask the server what it carries: the listing fills the station
                // browser, and channels it does not carry (e.g. a layout saved with the
                // old Demo stations) are removed when it arrives (`on_station_list`).
                self.discover_taiwan(&source, &open, now);
            }
        } else if source.has_stations() {
            self.fetch_stations(source, now);
        }
    }

    /// Opens the Taiwan broadband BHZ set in the Monitor and returns the streams to
    /// subscribe (the whole fallback set, all components).
    fn autofill_taiwan(&mut self) -> Vec<Nslc> {
        let streams = crate::backend::taiwan_fallback_streams();
        let bhz: Vec<Nslc> = streams
            .iter()
            .filter(|n| n.cha.eq_ignore_ascii_case("BHZ"))
            .cloned()
            .collect();
        self.state.workspace.open_channels(&bhz);
        self.monitor_autofilled = true;
        streams
    }

    /// Asks for `INFO STREAMS` (every stream of TW, IU and the networks already open,
    /// so open channels can be checked against it) and FDSN channel metadata for the
    /// Taiwan broadband set.
    fn discover_taiwan(&mut self, source: &DataSource, open: &[Nslc], now: Epoch) {
        let mut nets: Vec<String> = vec!["TW".into(), "IU".into()];
        for n in open {
            let net = n.net.to_ascii_uppercase();
            if !net.is_empty() && !nets.contains(&net) {
                nets.push(net);
            }
        }
        let info = self.state.cmd_fetch_stations(
            source.clone(),
            crate::backend::StationQuery {
                network: nets.join(","),
                channel: "*".into(),
                ..Default::default()
            },
            now,
        );
        self.send([info]);
        if let Some(meta) = self.config.sources.stations_for(source) {
            let cmd = self.state.cmd_fetch_stations(
                meta,
                crate::backend::StationQuery {
                    network: "TW,IU".into(),
                    station: "*,TATO".into(),
                    channel: "BH?".into(),
                    ..Default::default()
                },
                now,
            );
            self.send([cmd]);
        }
    }

    /// Folds a station listing: extra Taiwan BH streams are subscribed, and an
    /// auto-filled Monitor is ordered by latitude once coordinates exist.
    fn on_station_list(&mut self, source_name: &str, stations: &[qn_core::Station], now: Epoch) {
        if source_name == self.active_source().name() && self.active_source().is_realtime() {
            self.drop_unavailable_channels(stations, now);
        }
        if source_name == self.active_source().name() {
            let extra: Vec<Nslc> = stations
                .iter()
                .flat_map(|s| {
                    s.channels.iter().filter_map(|c| {
                        let n = Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha);
                        crate::backend::is_taiwan_live_stream(&n).then_some(n)
                    })
                })
                .collect();
            if !extra.is_empty() {
                self.queue_streams(extra, now);
            }
        }
        if stations.iter().any(|s| s.lat.is_finite()) {
            self.reorder_monitor();
        }
    }

    /// Removes open channels that the real-time server's own listing shows it does not
    /// carry: a channel whose network the listing covers but which is not in it (a
    /// layout saved with the old Demo stations, a renamed stream…). A Monitor left
    /// empty on the Taiwan source is refilled with the broadband default.
    fn drop_unavailable_channels(&mut self, listing: &[qn_core::Station], now: Epoch) {
        use std::collections::HashSet;
        let listed: HashSet<Nslc> = listing
            .iter()
            .flat_map(|s| {
                s.channels
                    .iter()
                    .map(|c| Nslc::new(&s.id.net, &s.id.sta, &c.loc, &c.cha))
            })
            .collect();
        if listed.is_empty() {
            return;
        }
        let nets: HashSet<String> = listing
            .iter()
            .map(|s| s.id.net.to_ascii_uppercase())
            .collect();
        let mut stale: Vec<Nslc> = self
            .state
            .workspace
            .views
            .iter()
            .flat_map(|v| v.channels.iter())
            .filter(|n| nets.contains(&n.net.to_ascii_uppercase()) && !listed.contains(*n))
            .cloned()
            .collect();
        stale.sort();
        stale.dedup();
        if !stale.is_empty() {
            for v in &mut self.state.workspace.views {
                for n in &stale {
                    v.remove_channel(n);
                }
            }
            self.state.notify.toast(
                LogLevel::Warn,
                tr_args("toast.removed_unavailable", &[("n", &stale.len())]),
                now,
            );
            let source = self.active_source();
            let empty = self
                .state
                .workspace
                .views
                .iter()
                .all(|v| v.channels.is_empty());
            if empty && crate::backend::is_taiwan_seedlink(&source) {
                let streams = self.autofill_taiwan();
                self.queue_streams(streams.clone(), now);
                self.backfill(&source, streams, now);
            }
        }
        self.repair_helicorder_channel(&listed, &nets);
    }

    /// A saved helicorder channel the server does not carry (or none at all) becomes
    /// the north-most vertical channel of the active view.
    fn repair_helicorder_channel(
        &mut self,
        listed: &std::collections::HashSet<Nslc>,
        nets: &std::collections::HashSet<String>,
    ) {
        let stale = self
            .state
            .workspace
            .helicorder
            .as_ref()
            .is_some_and(|n| nets.contains(&n.net.to_ascii_uppercase()) && !listed.contains(n));
        if stale {
            self.state.workspace.helicorder = None;
        }
        if self.state.workspace.helicorder.is_some() {
            return;
        }
        let channels = self
            .state
            .workspace
            .active()
            .map(|v| v.channels.clone())
            .unwrap_or_default();
        self.state.workspace.helicorder = preferred_helicorder(&channels, &self.state.stations);
    }

    fn queue_streams(&mut self, streams: Vec<Nslc>, now: Epoch) {
        let name = self.active_source().name().to_string();
        if self.state.is_connected(&name) {
            self.subscribe_extra(&name, streams, now);
        } else {
            self.pending_streams.extend(streams);
        }
    }

    fn flush_pending_streams(&mut self, name: &str, now: Epoch) {
        if self.pending_streams.is_empty() || name != self.active_source().name() {
            return;
        }
        let streams = std::mem::take(&mut self.pending_streams);
        self.subscribe_extra(name, streams, now);
    }

    /// Adds discovered BHZ rows to an auto-filled Monitor and subscribes to the new streams.
    fn subscribe_extra(&mut self, name: &str, streams: Vec<Nslc>, now: Epoch) {
        if !self.monitor_autofilled || streams.is_empty() {
            return;
        }
        let mut chans = self
            .state
            .workspace
            .active()
            .map(|v| v.channels.clone())
            .unwrap_or_default();
        let mut added = Vec::new();
        for n in &streams {
            if n.cha.eq_ignore_ascii_case("BHZ") && !chans.contains(n) {
                chans.push(n.clone());
                added.push(n.clone());
            }
        }
        self.state.workspace.active_mut().channels = chans;
        self.reorder_monitor();
        let source = self.active_source();
        if !added.is_empty() {
            self.backfill(&source, added, now);
        }
        self.send([crate::backend::Command::Subscribe {
            source_name: name.to_string(),
            streams,
        }]);
    }

    /// Orders the auto-filled Monitor's channels from north to south. Channels whose
    /// station has no coordinates stay at the bottom, in their previous order.
    fn reorder_monitor(&mut self) {
        if !self.monitor_autofilled {
            return;
        }
        let Some(view) = self.state.workspace.active() else {
            return;
        };
        let mut keyed: Vec<(Option<f64>, Nslc)> = view
            .channels
            .iter()
            .map(|n| {
                let lat = self
                    .state
                    .stations
                    .get(&n.station_id())
                    .map(|s| s.lat)
                    .filter(|lat| lat.is_finite());
                (lat, n.clone())
            })
            .collect();
        keyed.sort_by(|a, b| match (a.0, b.0) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        self.state.workspace.active_mut().channels = keyed.into_iter().map(|(_, n)| n).collect();
    }

    /// Lists stations of a source with the station browser's query: a SeedLink server's
    /// streams (`INFO STREAMS`), or an FDSN station query (refused when it names no
    /// network, station or region — that would be the whole world).
    pub fn fetch_stations(&mut self, source: DataSource, now: Epoch) {
        let query = self.ui.sources.query(self.config.map.center);
        match &source {
            DataSource::Fdsn(_)
                if query.network.is_empty()
                    && query.station.is_empty()
                    && query.region.is_none() =>
            {
                self.state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.query_too_broad"), now);
                return;
            }
            DataSource::Fdsn(f) if !f.station => {
                self.state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.no_station_service"), now);
                return;
            }
            _ => {}
        }
        let cmd = self.state.cmd_fetch_stations(source, query, now);
        self.send([cmd]);
    }

    /// A picking command without the wave views' state machine (palette, menus, chords with
    /// modifiers): P/S at the pointer; the others on the selected pick, else the nearest one
    /// on the hovered station. Same edits, same undo.
    fn pick_command(&mut self, action: Action) {
        let settings = self.pick_settings();
        let hover = self.ui.hover.clone();
        match action {
            Action::PickP | Action::PickS => {
                let Some((nslc, t)) = hover else { return };
                let phase = if action == Action::PickP {
                    qn_core::Phase::P
                } else {
                    qn_core::Phase::S
                };
                let pick = manual_pick(&nslc, phase, t, &settings, &self.state.event);
                self.state.edit(PickEdit::Upsert(pick));
                self.ui.selected_pick = Some((nslc.station_id(), phase));
                return;
            }
            _ => {}
        }
        let Some((sta, phase)) = key_target(
            self.ui.selected_pick.as_ref(),
            hover.as_ref().map(|(n, t)| (n, *t)),
            &self.state.event,
        ) else {
            return;
        };
        let current = self
            .state
            .event
            .picks_for(&sta)
            .into_iter()
            .find(|p| p.phase == phase)
            .map(|p| p.polarity);
        let edit = match action {
            Action::PolarityUp | Action::PolarityDown | Action::PolarityUnknown => {
                let wanted = match action {
                    Action::PolarityUp => qn_core::Polarity::Up,
                    Action::PolarityDown => qn_core::Polarity::Down,
                    _ => qn_core::Polarity::Unknown,
                };
                PickEdit::SetPolarity {
                    sta: sta.clone(),
                    phase,
                    polarity: toggled_polarity(current, wanted),
                }
            }
            Action::Weight0
            | Action::Weight1
            | Action::Weight2
            | Action::Weight3
            | Action::Weight4 => PickEdit::SetWeight {
                sta: sta.clone(),
                phase,
                weight: match action {
                    Action::Weight0 => 0,
                    Action::Weight1 => 1,
                    Action::Weight2 => 2,
                    Action::Weight3 => 3,
                    _ => 4,
                },
            },
            Action::DeletePick => {
                if self.ui.selected_pick.as_ref() == Some(&(sta.clone(), phase)) {
                    self.ui.selected_pick = None;
                }
                PickEdit::Remove {
                    sta: sta.clone(),
                    phase,
                }
            }
            _ => return,
        };
        self.state.edit(edit);
        if self.ui.selected_pick.is_none() && action != Action::DeletePick {
            self.ui.selected_pick = Some((sta, phase));
        }
    }

    fn file_dialog(&self, title_key: &str, ext: &str, save: Option<&str>) -> Option<PathBuf> {
        if !self.options.dialogs {
            return None;
        }
        let d = rfd::FileDialog::new()
            .set_title(tr(title_key))
            .add_filter(ext.to_uppercase(), &[ext]);
        match save {
            Some(name) => d.set_file_name(name).save_file(),
            None => d.pick_file(),
        }
    }

    fn default_file_name(&self, ext: &str) -> String {
        let base = if self.state.event.id.is_empty() {
            match &self.state.event.origin {
                Some(o) => qn_core::time::format(o.hypo.time, "%Y%m%d_%H%M%S"),
                None => "event".to_string(),
            }
        } else {
            self.state.event.id.clone()
        };
        format!("{base}.{ext}")
    }

    /// Executes an action.
    pub fn run_action(&mut self, action: Action, now: Epoch) {
        let live_end = self.live_end(now);
        match action {
            Action::OpenPalette => {
                // One modal at a time. Settings, About and the quit dialog win:
                // the palette does not open on top of them.
                let blocked = self.ui.settings_open || self.ui.about_open || self.ui.confirm_quit;
                if !blocked {
                    self.ui.palette.toggle();
                }
            }
            Action::OpenSettings => {
                let open = !self.ui.settings_open;
                self.ui.palette.open = false;
                self.ui.about_open = false;
                self.ui.confirm_quit = false;
                self.ui.settings_open = open;
                if !open {
                    self.ui.capture_chord = None;
                }
            }
            Action::ToggleTheme => {
                // Cycles Dark → Light → System → Dark, the same enum as the
                // settings radios, so System is not dropped by the shortcut.
                // A toast names the result.
                let next = match self.config.appearance.theme {
                    ThemeMode::Dark => ThemeMode::Light,
                    ThemeMode::Light => ThemeMode::System,
                    ThemeMode::System => ThemeMode::Dark,
                };
                self.config.appearance.theme = next;
                self.config_changed();
                self.state
                    .notify
                    .toast(LogLevel::Info, tr(next.i18n_key()), now);
            }
            Action::CycleLanguage => {
                self.config.general.language = self.config.general.language.next();
                self.config_changed();
            }
            Action::About => {
                self.ui.palette.open = false;
                self.ui.settings_open = false;
                self.ui.confirm_quit = false;
                self.ui.about_open = true;
            }
            Action::Quit => self.request_quit(),
            Action::ShowSources
            | Action::ShowWaveView
            | Action::ShowHelicorder
            | Action::ShowMap
            | Action::ShowEvent
            | Action::ShowCatalog
            | Action::ShowLog
                if self.config.layout.mode == crate::config::LayoutMode::Clean =>
            {
                self.show_clean(action, now)
            }
            Action::ShowSources => self.dock_requests.push(DockRequest::Focus(Pane::Sources)),
            Action::ShowWaveView => {
                let id = self.state.workspace.active_mut().id;
                self.dock_requests.push(DockRequest::Focus(Pane::Waves(id)));
            }
            Action::ShowHelicorder => self
                .dock_requests
                .push(DockRequest::Focus(Pane::Helicorder)),
            Action::ShowMap => self.dock_requests.push(DockRequest::Focus(Pane::Map)),
            Action::ShowEvent => self.dock_requests.push(DockRequest::Focus(Pane::Event)),
            Action::ShowCatalog => self.dock_requests.push(DockRequest::Focus(Pane::Catalog)),
            Action::ShowLog => self.dock_requests.push(DockRequest::Focus(Pane::Log)),
            Action::ToggleLayout => {
                use crate::config::LayoutMode;
                self.config.layout.mode = match self.config.layout.mode {
                    LayoutMode::Clean => LayoutMode::Custom,
                    LayoutMode::Custom => LayoutMode::Clean,
                };
                self.ui.seen_active_view = None;
                self.config_changed();
            }
            Action::NewWaveView => {
                let span = self.config.data.live_span_s;
                let id = self.state.workspace.new_view(
                    String::new(),
                    Vec::new(),
                    ViewWindow::Live { span_s: span },
                );
                self.dock_requests.push(DockRequest::Focus(Pane::Waves(id)));
            }
            Action::ResetLayout => {
                self.dock_requests.push(DockRequest::Reset);
                let mode = self.config.layout.mode;
                self.config.layout = crate::config::LayoutConfig {
                    mode,
                    ..Default::default()
                };
                self.ui.seen_active_view = None;
                self.config_changed();
            }
            Action::Connect => self.connect_active(now),
            Action::Disconnect => {
                let name = self.active_source().name().to_string();
                let cmd = self.state.cmd_disconnect(&name, now);
                self.send([cmd]);
            }
            Action::StreamSelected => {
                let nslcs: Vec<Nslc> = self.ui.sources.selected.iter().cloned().collect();
                if nslcs.is_empty() {
                    self.state
                        .notify
                        .toast(LogLevel::Info, tr("toast.select_channels_first"), now);
                } else {
                    self.stream_channels(nslcs, now);
                }
            }
            Action::RefreshStations => {
                let source = self.active_source();
                self.fetch_stations(source, now);
            }
            Action::FetchCatalog => {
                if let Some(source) = self.ui.catalog.source(&self.config) {
                    let query = self.ui.catalog.query(now);
                    let cmd = self.state.cmd_fetch_catalog(source, query, now);
                    self.send([cmd]);
                    self.dock_requests.push(DockRequest::Focus(Pane::Catalog));
                } else {
                    self.state
                        .notify
                        .toast(LogLevel::Warn, tr("toast.no_event_service"), now);
                }
            }
            Action::ZoomIn | Action::ZoomOut => {
                let factor = if action == Action::ZoomIn { 0.5 } else { 2.0 };
                let about = self.ui.hover.as_ref().map(|h| h.1);
                let view = self
                    .ui
                    .hover_view
                    .and_then(|id| self.state.workspace.view(id).map(|v| v.id));
                let ws = &mut self.state.workspace;
                let v = match view.and_then(|id| ws.view_mut(id)) {
                    Some(v) => v,
                    None => ws.active_mut(),
                };
                v.zoom(factor, about, live_end);
            }
            Action::PanLeft | Action::PanRight => {
                let v = self.state.workspace.active_mut();
                let span = v.resolve(live_end).duration();
                let dir = if action == Action::PanLeft { -1.0 } else { 1.0 };
                v.pan(dir * 0.25 * span, live_end);
            }
            Action::FollowLive => {
                let analyze = self.config.layout.mode == crate::config::LayoutMode::Clean
                    && self.config.layout.workspace == crate::config::WorkspaceMode::Analyze;
                if !analyze {
                    self.state.workspace.active_mut().follow_live(live_end);
                }
            }
            Action::ToggleFilter => {
                let v = self.state.workspace.active_mut();
                v.filter.kind = if v.filter.is_active() {
                    FilterKind::None
                } else {
                    FilterKind::Bandpass
                };
                let cmd = self.state.cmd_filter_active_view(now);
                self.send(cmd);
            }
            Action::ViewWave => self.apply_channel_view(ChannelView::Wave, now),
            Action::ViewSpectra => self.apply_channel_view(ChannelView::Spectra, now),
            Action::ViewSpectrogram => self.apply_channel_view(ChannelView::Spectrogram, now),
            Action::ViewParticle => self.apply_channel_view(ChannelView::ParticleMotion, now),
            Action::NextChannel => self.state.workspace.select_relative(1),
            Action::PrevChannel => self.state.workspace.select_relative(-1),
            Action::PickP
            | Action::PickS
            | Action::PolarityUp
            | Action::PolarityDown
            | Action::PolarityUnknown
            | Action::Weight0
            | Action::Weight1
            | Action::Weight2
            | Action::Weight3
            | Action::Weight4
            | Action::DeletePick => self.pick_command(action),
            Action::Undo => {
                if !self.state.undo() {
                    self.state
                        .notify
                        .toast(LogLevel::Info, tr("toast.nothing_to_undo"), now);
                }
            }
            Action::Redo => {
                if !self.state.redo() {
                    self.state
                        .notify
                        .toast(LogLevel::Info, tr("toast.nothing_to_redo"), now);
                }
            }
            Action::AutoPick => {
                let method = self.ui.event.method;
                match self
                    .state
                    .cmd_autopick(method, self.config.picking.params, now)
                {
                    Some(cmd) => self.send([cmd]),
                    None => self
                        .state
                        .notify
                        .toast(LogLevel::Warn, tr("toast.no_channels"), now),
                }
            }
            Action::AutoLocate => {
                let method = self.ui.event.method;
                match self.state.cmd_auto_locate(
                    method,
                    self.config.picking.params,
                    self.config.locator.clone(),
                    now,
                ) {
                    Some(cmd) => self.send([cmd]),
                    None => self
                        .state
                        .notify
                        .toast(LogLevel::Warn, tr("toast.no_channels"), now),
                }
            }
            Action::Locate => {
                let cmd = self.state.cmd_locate(
                    self.config.locator.clone(),
                    self.ui.event.method,
                    self.config.picking.params,
                    now,
                );
                self.send([cmd]);
            }
            Action::BuildTables => match self.state.cmd_build_tables(now) {
                Some(cmd) => self.send([cmd]),
                None => self
                    .state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.no_table_stations"), now),
            },
            Action::Magnitude => {
                let cmd = self
                    .state
                    .cmd_magnitudes(vec![MagType::ML, MagType::Mw, MagType::Mpd], now);
                self.send([cmd]);
            }
            Action::TheoreticalArrivals => match self
                .state
                .cmd_theoretical(self.config.locator.model.clone(), now)
            {
                Some(cmd) => self.send([cmd]),
                None => self
                    .state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.no_origin"), now),
            },
            Action::ClearEvent => {
                self.state.edit(crate::state::picking::PickEdit::ClearAll);
                self.state.event.origin = None;
                self.state.event.magnitudes.clear();
                self.state.theoretical.clear();
                self.state.selected_catalog = None;
                self.state.clear_pick_judgement();
            }
            Action::SaveEvent => {
                let name = self.default_file_name("json");
                if let Some(path) = self.file_dialog("dialog.save_event", "json", Some(&name)) {
                    let cmd = self.state.cmd_save(path, now);
                    self.send([cmd]);
                }
            }
            Action::LoadEvent => {
                if let Some(path) = self.file_dialog("dialog.load_event", "json", None) {
                    let cmd = self.state.cmd_load(path, now);
                    self.send([cmd]);
                }
            }
            Action::ExportHypo71
            | Action::ExportCsv
            | Action::ExportQuakeMl
            | Action::ExportMseed => {
                let (ext, format) = match action {
                    Action::ExportHypo71 => ("pha", ExportFormat::Hypo71Phase),
                    Action::ExportQuakeMl => ("xml", ExportFormat::QuakeMl),
                    Action::ExportMseed => ("mseed", ExportFormat::MiniSeed),
                    _ => ("csv", ExportFormat::PicksCsv),
                };
                let name = self.default_file_name(ext);
                if let Some(path) = self.file_dialog("dialog.export", ext, Some(&name)) {
                    let cmd = self.state.cmd_export(path, format, now);
                    self.send([cmd]);
                }
            }
        }
    }

    /// Quits, or first asks for confirmation when there are unsaved picks.
    pub fn request_quit(&mut self) {
        if self.config.general.confirm_on_exit
            && self.state.event_dirty
            && !self.state.event.picks.is_empty()
        {
            self.ui.palette.open = false;
            self.ui.settings_open = false;
            self.ui.about_open = false;
            self.ui.confirm_quit = true;
        } else {
            self.quit = true;
        }
    }

    /// Opens channels in the active view. A real-time source connects or subscribes, and
    /// SeedLink fills the view's window from the FDSN waveform provider (live packets then
    /// continue the record). An FDSN source fetches the view's window.
    pub fn open_channels(&mut self, nslcs: Vec<Nslc>, now: Epoch) {
        if nslcs.is_empty() {
            return;
        }
        // A manual open owns the layout: coordinates must not reorder it afterwards.
        self.monitor_autofilled = false;
        self.stream_channels(nslcs, now);
        let id = self.state.workspace.active_mut().id;
        self.dock_requests.push(DockRequest::Focus(Pane::Waves(id)));
    }

    /// Streams channels from the active source (connecting if needed) and backfills them.
    pub fn stream_channels(&mut self, nslcs: Vec<Nslc>, now: Epoch) {
        let source = self.active_source();
        let cmds = self
            .state
            .cmd_stream_selected(source.clone(), nslcs.clone(), now);
        self.send(cmds);
        self.backfill(&source, nslcs, now);
    }

    /// Fills the active view's window for channels streamed from SeedLink, from the FDSN
    /// waveform provider (skipping channels whose live data already covers it).
    pub fn backfill(&mut self, source: &DataSource, nslcs: Vec<Nslc>, now: Epoch) {
        if !self.config.data.backfill || !matches!(source, DataSource::SeedLink(_)) {
            return;
        }
        let Some(provider) = self.config.sources.waveform_fdsn().cloned() else {
            return;
        };
        let window = self.state.active_window(self.live_end(now));
        let missing: Vec<Nslc> = nslcs
            .into_iter()
            .filter(|n| {
                self.state
                    .streams
                    .live(n)
                    .and_then(|b| b.start())
                    .is_none_or(|s| s > window.start + 1.0)
            })
            .collect();
        self.send_wave_fetch(provider, missing, window, now, true);
    }

    /// The archive that can fill a helicorder: the active FDSN source when it
    /// serves dataselect, otherwise the configured waveform provider.
    fn helicorder_provider(&self) -> Option<crate::backend::FdsnProvider> {
        match self.active_source() {
            DataSource::Fdsn(f) if f.dataselect => Some(f),
            _ => self.config.sources.waveform_fdsn().cloned(),
        }
    }

    /// Requests the parts of the helicorder span this channel does not already hold.
    /// Gaps of about two seconds or less are left to the live stream.
    pub fn backfill_helicorder(&mut self, now: Epoch) {
        self.heli_fetches
            .retain(|f| self.state.pending.contains_key(&f.id));
        let Some(nslc) = self.state.workspace.helicorder.clone() else {
            return;
        };
        let Some(provider) = self.helicorder_provider() else {
            return;
        };
        let end = self.live_end(now);
        let row = (self.config.data.helicorder_row_minutes * 60.0).max(10.0);
        let rows = crate::ui::helicorder::heli_rows(
            end,
            self.config.data.helicorder_hours,
            self.config.data.helicorder_row_minutes,
        );
        let Some(oldest) = rows.first().map(|r| r.start) else {
            return;
        };
        let start = oldest - row;
        let buf = self.state.streams.display_buffer(&nslc, start, end);
        let holes = crate::state::streams::StreamStore::missing_intervals(buf, start, end, 2.0);
        for (a, b) in holes {
            let window = TimeWindow::new(a, b.min(end));
            if window.duration() <= 2.0 {
                continue;
            }
            if self
                .heli_fetches
                .iter()
                .any(|f| f.nslc == nslc && f.window.overlaps(&window))
            {
                continue;
            }
            let Some(cmd) = self.state.cmd_backfill(
                DataSource::Fdsn(provider.clone()),
                vec![nslc.clone()],
                window,
                now,
            ) else {
                continue;
            };
            if let Some(id) = cmd.id() {
                self.heli_fetches.push(HeliFetch {
                    id,
                    nslc: nslc.clone(),
                    window,
                });
            }
            self.send([cmd]);
        }
    }

    /// How many seconds of live data the open views and the helicorder need kept.
    fn visible_keep(&self, now: Epoch) -> f64 {
        let mut keep = self
            .config
            .data
            .retention_s
            .max(self.config.data.helicorder_keep_s());
        let end = self.live_end(now);
        for view in &self.state.workspace.views {
            let w = view.resolve(end);
            // A window that reaches the live horizon has to stay in the live buffer.
            // A window entirely in the past is stored in the archive buffer instead.
            if w.end > end - keep {
                keep = keep.max(end - w.start);
            }
        }
        keep.min(7.0 * 86400.0)
    }

    fn expand_retention(&mut self, now: Epoch) {
        let keep = self.visible_keep(now);
        if self.state.streams.retention_s() != keep {
            self.state.streams.set_retention(keep);
        }
    }

    /// True when a view's missing data should join the live buffer. A window that
    /// reaches the clock, or that overlaps the samples already streaming, is one
    /// span: every chunk of it goes into the live buffer so the view does not flip
    /// to a partial archive. A window sitting entirely in the past uses the archive
    /// buffer, which is not trimmed.
    fn view_joins_live(&self, nslc: &Nslc, window: &TimeWindow, now: Epoch) -> bool {
        if window.end >= now - crate::state::streams::ARCHIVE_MIN_GAP_S {
            return true;
        }
        if let Some(buf) = self.state.streams.live(nslc)
            && let (Some(bs), Some(be)) = (buf.start(), buf.end())
            && window.start <= be + crate::state::streams::ARCHIVE_MIN_GAP_S
            && window.end >= bs - crate::state::streams::ARCHIVE_MIN_GAP_S
        {
            return true;
        }
        false
    }

    fn send_wave_fetch(
        &mut self,
        provider: crate::backend::FdsnProvider,
        nslcs: Vec<Nslc>,
        window: TimeWindow,
        now: Epoch,
        join_live: bool,
    ) {
        let Some(cmd) = (if join_live {
            self.state
                .cmd_backfill(DataSource::Fdsn(provider), nslcs.clone(), window, now)
        } else {
            self.state
                .cmd_fetch_archive(DataSource::Fdsn(provider), nslcs.clone(), window, now)
        }) else {
            return;
        };
        if let Some(id) = cmd.id() {
            self.wave_fetches.push(WaveFetch { id, nslcs, window });
        }
        self.send([cmd]);
    }

    fn finish_wave_fetch(&mut self, id: crate::backend::RequestId, failed: bool, now: Epoch) {
        let Some(i) = self.wave_fetches.iter().position(|f| f.id == id) else {
            return;
        };
        let fetch = self.wave_fetches.remove(i);
        self.state.pending.remove(&id);
        if failed {
            return;
        }
        let end = fetch.window.end.min(now);
        for nslc in fetch.nslcs {
            let holes = crate::state::streams::StreamStore::union_missing(
                &[
                    self.state.streams.live(&nslc),
                    self.state.streams.archive(&nslc),
                ],
                fetch.window.start,
                end,
                crate::state::streams::ARCHIVE_MIN_GAP_S,
            );
            let uncovered: f64 = holes.iter().map(|(a, b)| b - a).sum();
            if uncovered >= end - fetch.window.start - crate::state::streams::ARCHIVE_MIN_GAP_S {
                self.archive_misses.push(ArchiveMiss {
                    nslc,
                    window: TimeWindow::new(fetch.window.start, end),
                });
            }
        }
    }

    /// Requests the parts of every wave view the buffers do not already hold.
    /// At most [`ARCHIVE_CONCURRENCY`](crate::state::streams::ARCHIVE_CONCURRENCY)
    /// requests are in flight, and a span longer than
    /// [`ARCHIVE_CHUNK_S`](crate::state::streams::ARCHIVE_CHUNK_S) is split.
    /// Nothing is asked past the clock. An interval the archive has already
    /// answered empty is not asked again.
    pub fn backfill_views(&mut self, now: Epoch) {
        use crate::state::streams::{
            ARCHIVE_CHUNK_S, ARCHIVE_CONCURRENCY, ARCHIVE_DEBOUNCE_S, ARCHIVE_MIN_GAP_S,
            plan_archive_fetches,
        };
        self.wave_archive_not_before = Some(now + ARCHIVE_DEBOUNCE_S);
        if !self.config.data.backfill {
            return;
        }
        let Some(provider) = self.helicorder_provider() else {
            return;
        };
        let end = self.live_end(now);
        // A view draws one buffer per channel, so samples of a window that reaches the
        // live data must be in the live buffer. Some may still be in the archive buffer,
        // fetched while the window lay entirely in the past.
        let joiners: Vec<(Nslc, TimeWindow)> = self
            .state
            .workspace
            .views
            .iter()
            .flat_map(|view| {
                let shown = view.resolve(end);
                view.channels
                    .iter()
                    .filter(|n| self.view_joins_live(n, &shown, end))
                    .map(|n| (n.clone(), shown))
                    .collect::<Vec<_>>()
            })
            .collect();
        for (n, w) in &joiners {
            self.state
                .streams
                .absorb_archive(n, w.start, w.end.min(end));
        }
        let mut missing = Vec::new();
        for view in &self.state.workspace.views {
            let w = view.resolve(end);
            let wend = w.end.min(end);
            for n in &view.channels {
                for (a, b) in crate::state::streams::StreamStore::union_missing(
                    &[self.state.streams.live(n), self.state.streams.archive(n)],
                    w.start,
                    wend,
                    ARCHIVE_MIN_GAP_S,
                ) {
                    missing.push((n.clone(), a, b));
                }
            }
        }
        let mut skip = Vec::new();
        for f in &self.wave_fetches {
            for n in &f.nslcs {
                skip.push((n.clone(), f.window.start, f.window.end));
            }
        }
        for m in &self.archive_misses {
            skip.push((m.nslc.clone(), m.window.start, m.window.end));
        }
        let room = ARCHIVE_CONCURRENCY.saturating_sub(self.wave_fetches.len());
        for fetch in plan_archive_fetches(&missing, &skip, end, ARCHIVE_CHUNK_S, room) {
            let window = TimeWindow::new(fetch.start, fetch.end.min(end));
            let mut live = Vec::new();
            let mut archived = Vec::new();
            for n in fetch.nslcs {
                let joins = joiners
                    .iter()
                    .any(|(c, shown)| c == &n && shown.overlaps(&window));
                if joins {
                    live.push(n);
                } else {
                    archived.push(n);
                }
            }
            if !live.is_empty() {
                self.send_wave_fetch(provider.clone(), live, window, now, true);
            }
            if !archived.is_empty() {
                self.send_wave_fetch(provider.clone(), archived, window, now, false);
            }
        }
    }

    /// Archive requests still waiting on a reply.
    pub fn archive_in_flight(&self) -> usize {
        self.wave_fetches.len()
    }

    /// Windows of `nslc` the archive has already reported empty.
    pub fn archive_misses(&self, nslc: &Nslc) -> Vec<TimeWindow> {
        self.archive_misses
            .iter()
            .filter(|m| &m.nslc == nslc)
            .map(|m| m.window)
            .collect()
    }

    /// Loading and known-empty pieces of `window` for one channel, clipped to the
    /// holes that are still empty. The first list is in flight (draw the hatch);
    /// the second is known to be absent.
    pub(crate) fn wave_archive_marks(
        &self,
        nslc: &Nslc,
        window: &TimeWindow,
    ) -> (Vec<TimeWindow>, Vec<TimeWindow>) {
        let holes = crate::state::streams::StreamStore::union_missing(
            &[
                self.state.streams.live(nslc),
                self.state.streams.archive(nslc),
            ],
            window.start,
            window.end,
            crate::state::streams::ARCHIVE_MIN_GAP_S,
        );
        let clip = |spans: Vec<TimeWindow>| {
            let mut out = Vec::new();
            for (hs, he) in &holes {
                for s in &spans {
                    let a = hs.max(s.start);
                    let b = he.min(s.end);
                    if b - a > crate::state::streams::ARCHIVE_MIN_GAP_S {
                        out.push(TimeWindow::new(a, b));
                    }
                }
            }
            out
        };
        let loading = self
            .wave_fetches
            .iter()
            .filter(|f| f.nslcs.contains(nslc))
            .map(|f| f.window)
            .collect();
        let empty = self.archive_misses(nslc);
        (clip(loading), clip(empty))
    }

    /// Gaps of `nslc` that a helicorder fetch is still waiting on.
    pub(crate) fn helicorder_loading(&self, nslc: &Nslc) -> Vec<TimeWindow> {
        self.heli_fetches
            .iter()
            .filter(|f| &f.nslc == nslc)
            .map(|f| f.window)
            .collect()
    }

    /// Status text of the active source.
    pub fn active_status(&self) -> ConnectionStatus {
        self.state
            .connections
            .get(self.active_source().name())
            .cloned()
            .unwrap_or_default()
    }

    /// Localised label of an action with its shortcut.
    pub fn action_label(&self, a: Action) -> (String, Option<String>) {
        (tr(a.i18n_key()).to_string(), self.keys.label(a))
    }

    /// A toast with a formatted message.
    pub fn toast(&mut self, level: LogLevel, key: &str, args: &[(&str, &dyn std::fmt::Display)]) {
        let now = self.now();
        self.state.notify.toast(level, tr_args(key, args), now);
    }
}

/// North-most vertical channel, or the north-most channel when none is vertical.
/// Stations without a finite latitude keep their order, after those that have one.
fn preferred_helicorder(
    channels: &[Nslc],
    stations: &std::collections::BTreeMap<qn_core::StationId, qn_core::Station>,
) -> Option<Nslc> {
    let mut chans = channels.to_vec();
    chans.sort_by(|a, b| {
        let lat = |n: &Nslc| {
            stations
                .get(&n.station_id())
                .map(|s| s.lat)
                .filter(|lat| lat.is_finite())
        };
        match (lat(a), lat(b)) {
            (Some(x), Some(y)) => y.total_cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
    chans
        .iter()
        .find(|n| n.is_vertical())
        .cloned()
        .or_else(|| chans.first().cloned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Command, ConnectionStatus, Message, NullBackend};
    use qn_core::{Phase, Pick};
    use std::sync::Mutex;

    fn app_with(backend: NullBackend) -> App {
        let mut config = Config::default();
        config.general.auto_connect = false;
        App::new(config, Box::new(backend), AppOptions::default())
            .with_clock(Arc::new(|| 1_700_000_000.0))
    }

    #[test]
    fn spectrogram_request_computes_past_the_visible_edges() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let view = app.core.state.workspace.active().unwrap().id;
        let nslc = Nslc::new("TW", "YULB", "", "BHZ");
        let visible = TimeWindow::new(100.0, 220.0);
        app.core.ui.spectrogram_params.window_s = 2.56;
        let now = app.core.now();
        app.core
            .request_spectrogram(view, nslc.clone(), visible, now);
        let (id, window) = b
            .take_sent()
            .into_iter()
            .find_map(|c| match c {
                Command::ComputeSpectrogram { id, window, .. } => Some((id, window)),
                _ => None,
            })
            .expect("a spectrogram command");
        let padded = crate::backend::dsp::spectrogram_compute_window(visible, 2.56);
        assert_eq!(window, padded);
        assert!((window.start - (visible.start - 1.28)).abs() < 1e-9);
        assert_eq!(
            app.core
                .state
                .spectrogram_pending
                .get(&(view, nslc.clone()))
                .unwrap()
                .window,
            visible
        );
        crate::state::apply(
            &mut app.core.state,
            Message::Spectrogram {
                id,
                grid: crate::backend::SpectrogramGrid {
                    nslc: nslc.clone(),
                    t0: padded.start,
                    dt: 0.4,
                    f0: 0.0,
                    df: 1.0,
                    n_time: 2,
                    n_freq: 1,
                    db: vec![0.0, 0.0],
                },
            },
            now,
        );
        let held = app.core.state.view_spectrograms.get(&(view, nslc)).unwrap();
        assert_eq!(held.t0, visible.start);
        assert_eq!(held.t1, visible.end);
        assert!((held.window_len - visible.duration()).abs() < 1e-9);
    }

    #[test]
    fn the_app_reads_time_only_through_the_network_clock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let needles = [
            "qn_core::time::".to_string() + "now",
            "SystemTime::".to_string() + "now",
        ];
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if entry.file_type().unwrap().is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for (i, line) in text.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    for needle in &needles {
                        assert!(
                            !code.contains(needle),
                            "{}:{} calls the system clock directly",
                            path.display(),
                            i + 1
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn picking_actions_edit_the_event_with_undo() {
        let b = NullBackend::new();
        let mut app = app_with(b);
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        app.core.ui.hover = Some((z.clone(), 1_699_999_990.0));
        app.core.ui.hover_view = Some(app.core.state.workspace.active().unwrap().id);
        let now = app.core.now();
        app.core.run_action(Action::PickP, now);
        app.core.run_action(Action::PolarityUp, now);
        app.core.run_action(Action::Weight2, now);
        let p = &app.core.state.event.picks[0];
        assert_eq!(
            (p.phase, p.weight, p.polarity),
            (Phase::P, 2, qn_core::Polarity::Up)
        );
        app.core.run_action(Action::Undo, now);
        assert_eq!(app.core.state.event.picks[0].weight, 0);
        app.core.run_action(Action::Redo, now);
        assert_eq!(app.core.state.event.picks[0].weight, 2);
        app.core.run_action(Action::DeletePick, now);
        assert!(app.core.state.event.picks.is_empty());
    }

    #[test]
    fn event_actions_send_commands() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        app.core.state.event.upsert_pick(Pick::manual(
            Nslc::new("TW", "HWA", "", "HHZ"),
            Phase::P,
            now,
        ));
        app.core.run_action(Action::Locate, now);
        app.core.run_action(Action::Magnitude, now);
        app.core.run_action(Action::AutoPick, now); // no channels: toast, no command
        app.core
            .state
            .workspace
            .open_channels(&[Nslc::new("TW", "NACB", "", "BHZ")]);
        app.core.run_action(Action::Connect, now);
        app.core.run_action(Action::FetchCatalog, now);
        let sent = b.take_sent();
        assert!(matches!(sent[0], Command::Locate { .. }));
        assert!(matches!(sent[1], Command::ComputeMagnitudes { .. }));
        assert!(matches!(sent[2], Command::Connect { .. }));
        assert!(matches!(sent[3], Command::FetchWaveforms { .. }));
        // Then the Taiwan source's discovery: INFO STREAMS and FDSN metadata.
        assert!(matches!(sent[4], Command::FetchStations { .. }));
        assert!(matches!(sent[5], Command::FetchStations { .. }));
        assert!(matches!(sent[6], Command::FetchCatalog { .. }));
        assert_eq!(sent.len(), 7);
        assert!(app.core.state.busy());
    }

    #[test]
    fn empty_workspace_connects_the_taiwan_fallback_and_shows_bhz() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        app.core.run_action(Action::Connect, now);
        let sent = b.take_sent();
        let streams = match sent.iter().find(|c| matches!(c, Command::Connect { .. })) {
            Some(Command::Connect { source, streams }) => {
                assert_eq!(source.name(), crate::backend::TAIWAN_SOURCE_NAME);
                streams.clone()
            }
            _ => panic!("{sent:?}"),
        };
        assert_eq!(streams, crate::backend::taiwan_fallback_streams());
        let view = app.core.state.workspace.active().unwrap();
        assert!(view.channels.iter().all(|n| n.cha == "BHZ"));
        assert!(view.channels.iter().any(|n| n.sta == "NACB"));
        assert!(
            view.channels
                .iter()
                .any(|n| n.net == "IU" && n.sta == "TATO" && n.loc == "00" && n.cha == "BHZ")
        );
        assert!(view.channels.iter().all(|n| n.loc != "10"));
        assert!(
            view.channels
                .iter()
                .all(|n| !(n.sta == "TATO" && n.loc.is_empty()))
        );
        assert!(sent.iter().any(|c| matches!(
            c,
            Command::FetchStations { source: crate::backend::DataSource::SeedLink(_), query, .. }
                if query.network == "TW,IU" && query.channel == "*"
        )));
        assert!(sent.iter().any(|c| matches!(
            c,
            Command::FetchStations { source: crate::backend::DataSource::Fdsn(p), query, .. }
                if p.name == "EarthScope" && query.station == "*,TATO" && query.channel == "BH?"
        )));
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::FetchWaveforms { .. }))
        );
    }

    #[test]
    fn coordinates_sort_the_autofilled_monitor_north_to_south() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        app.core.connect_active(now);
        b.take_sent();
        b.push(Message::Stations {
            id: None,
            source_name: "EarthScope".into(),
            stations: crate::backend::fixture_bh_stations(),
        });
        app.core.prepare(&egui::Context::default(), now);
        let chans = &app.core.state.workspace.active().unwrap().channels;
        let lats: Vec<Option<f64>> = chans
            .iter()
            .map(|n| {
                app.core
                    .state
                    .stations
                    .get(&n.station_id())
                    .map(|s| s.lat)
                    .filter(|lat| lat.is_finite())
            })
            .collect();
        let finite: Vec<f64> = lats.iter().copied().flatten().collect();
        assert!(finite.windows(2).all(|w| w[0] + 1e-9 >= w[1]), "{lats:?}");
        assert!(
            lats.iter().take_while(|l| l.is_some()).count() == finite.len(),
            "stations without coordinates stay at the bottom: {lats:?}"
        );
        assert_eq!(
            (chans[0].net.as_str(), chans[0].sta.as_str()),
            ("IU", "TATO")
        );
        assert!(chans.iter().any(|n| n.sta == "NACB"));
        // Coordinates do not add a station the fallback never subscribed.
        assert!(chans.iter().all(|n| !(n.net == "TW" && n.sta == "TATO")));
    }

    #[test]
    fn discovered_taiwan_streams_subscribe_once_the_session_is_up() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        app.core.connect_active(now);
        b.take_sent();
        let mut tato = qn_core::Station::new("TW", "TATO", f64::NAN, f64::NAN, 0.0);
        tato.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        tato.channels.push(qn_core::ChannelInfo {
            cha: "HHZ".into(),
            ..Default::default()
        });
        let mut anmo = qn_core::Station::new("IU", "ANMO", f64::NAN, f64::NAN, 0.0);
        anmo.channels.push(qn_core::ChannelInfo {
            loc: "00".into(),
            cha: "BHZ".into(),
            ..Default::default()
        });
        let mut iu = qn_core::Station::new("IU", "TATO", f64::NAN, f64::NAN, 0.0);
        for loc in ["", "10", "00"] {
            iu.channels.push(qn_core::ChannelInfo {
                loc: loc.into(),
                cha: "BHZ".into(),
                ..Default::default()
            });
        }
        b.push(Message::Stations {
            id: Some(1),
            source_name: crate::backend::TAIWAN_SOURCE_NAME.into(),
            stations: vec![tato, anmo, iu],
        });
        app.core.prepare(&egui::Context::default(), now);
        assert!(
            b.take_sent()
                .iter()
                .all(|c| !matches!(c, Command::Subscribe { .. })),
            "discovery waits until the session is connected"
        );
        b.push(Message::Connection {
            source_name: crate::backend::TAIWAN_SOURCE_NAME.into(),
            status: ConnectionStatus::Connected,
        });
        app.core.prepare(&egui::Context::default(), now);
        let sent = b.take_sent();
        let streams = match sent.iter().find(|c| matches!(c, Command::Subscribe { .. })) {
            Some(Command::Subscribe { streams, .. }) => streams,
            _ => panic!("{sent:?}"),
        };
        assert!(streams.contains(&Nslc::new("TW", "TATO", "", "BHZ")));
        assert!(!streams.iter().any(|n| n.cha == "HHZ"));
        assert!(!streams.iter().any(|n| n.sta == "ANMO"));
        assert!(
            streams
                .iter()
                .all(|n| !(n.net == "IU" && n.sta == "TATO" && n.loc != "00"))
        );
        let chans = &app.core.state.workspace.active().unwrap().channels;
        assert!(chans.contains(&Nslc::new("TW", "TATO", "", "BHZ")));
        assert!(chans.contains(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(chans.iter().all(|n| n.loc != "10"));
        assert!(
            chans
                .iter()
                .all(|n| !(n.net == "IU" && n.sta == "TATO" && n.loc.is_empty()))
        );
    }

    #[test]
    fn an_open_layout_is_not_replaced_by_the_taiwan_default() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let z = Nslc::new("IU", "ANMO", "00", "BHZ");
        app.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        app.core.connect_active(app.core.now());
        let sent = b.take_sent();
        match sent.iter().find(|c| matches!(c, Command::Connect { .. })) {
            Some(Command::Connect { streams, .. }) => assert_eq!(streams, &vec![z.clone()]),
            _ => panic!("{sent:?}"),
        }
        assert_eq!(app.core.state.workspace.active().unwrap().channels, vec![z]);
    }

    /// A server listing (`INFO STREAMS`) with these streams.
    fn listing(streams: &[Nslc]) -> Vec<qn_core::Station> {
        let mut out: Vec<qn_core::Station> = Vec::new();
        for n in streams {
            let ch = qn_core::ChannelInfo {
                loc: n.loc.clone(),
                cha: n.cha.clone(),
                ..Default::default()
            };
            match out.iter_mut().find(|s| s.id == n.station_id()) {
                Some(s) => s.channels.push(ch),
                None => {
                    let mut s = qn_core::Station::new(&n.net, &n.sta, f64::NAN, f64::NAN, 0.0);
                    s.channels.push(ch);
                    out.push(s);
                }
            }
        }
        out
    }

    #[test]
    fn channels_the_server_does_not_carry_are_removed_when_its_listing_arrives() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        // A layout saved in the Demo era: CWASN HH channels this server never had,
        // next to a real global stream it does carry.
        let stale = Nslc::new("TW", "NCU", "", "HHZ");
        let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
        app.core
            .state
            .workspace
            .open_channels(&[stale.clone(), anmo.clone()]);
        app.core.connect_active(now);
        let sent = b.take_sent();
        // Discovery always runs on the Taiwan source, over every stream of the open networks.
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::FetchStations { query, .. }
                if query.channel == "*" && query.network.split(',').any(|n| n == "TW"))),
            "{sent:?}"
        );
        let toasts = app.core.state.notify.toasts().len();
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        app.core.on_station_list(
            crate::backend::TAIWAN_SOURCE_NAME,
            &listing(&[nacb, anmo.clone()]),
            now,
        );
        assert_eq!(
            app.core.state.workspace.active().unwrap().channels,
            vec![anmo]
        );
        assert_eq!(app.core.state.notify.toasts().len(), toasts + 1);
        assert!(
            !app.core.monitor_autofilled,
            "a non-empty layout is not refilled"
        );
    }

    #[test]
    fn a_layout_of_only_unavailable_channels_is_refilled_with_the_taiwan_default() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let stale: Vec<Nslc> = ["NCU", "HWA", "SML"]
            .iter()
            .map(|s| Nslc::new("TW", s, "", "HHZ"))
            .collect();
        app.core.state.workspace.open_channels(&stale);
        app.core.connect_active(now);
        b.take_sent();
        let real = crate::backend::taiwan_fallback_streams();
        app.core
            .on_station_list(crate::backend::TAIWAN_SOURCE_NAME, &listing(&real), now);
        let view = app.core.state.workspace.active().unwrap();
        assert!(!view.channels.is_empty());
        assert!(
            view.channels
                .iter()
                .all(|n| n.cha == "BHZ" && !stale.contains(n))
        );
        assert!(app.core.monitor_autofilled);
        // The refilled view's north-most vertical is what the helicorder follows.
        assert!(app.core.state.workspace.helicorder.is_some());
        // An empty or failed listing removes nothing.
        let before = app.core.state.workspace.active().unwrap().channels.clone();
        app.core
            .on_station_list(crate::backend::TAIWAN_SOURCE_NAME, &[], now);
        assert_eq!(app.core.state.workspace.active().unwrap().channels, before);
    }

    #[test]
    fn a_stale_helicorder_channel_becomes_the_north_most_vertical() {
        let mut app = app_with(NullBackend::new());
        let now = app.core.now();
        let nacb_z = Nslc::new("TW", "NACB", "", "BHZ");
        let nacb_e = Nslc::new("TW", "NACB", "", "BHE");
        let yulb = Nslc::new("TW", "YULB", "", "BHZ");
        let demo = Nslc::new("TW", "DEMO", "", "BHZ");
        app.core
            .state
            .workspace
            .open_channels(&[yulb.clone(), nacb_e.clone(), nacb_z.clone()]);
        let mut nacb = qn_core::Station::new("TW", "NACB", 25.0, 121.0, 10.0);
        nacb.channels.push(qn_core::ChannelInfo {
            cha: "BHE".into(),
            ..Default::default()
        });
        nacb.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        let mut south = qn_core::Station::new("TW", "YULB", 22.0, 121.0, 10.0);
        south.channels.push(qn_core::ChannelInfo {
            cha: "BHZ".into(),
            ..Default::default()
        });
        app.core
            .state
            .stations
            .insert(nacb.id.clone(), nacb.clone());
        app.core
            .state
            .stations
            .insert(south.id.clone(), south.clone());
        let listing = vec![nacb, south];

        app.core.state.workspace.helicorder = Some(demo);
        app.core.drop_unavailable_channels(&listing, now);
        assert_eq!(
            app.core.state.workspace.helicorder.as_ref(),
            Some(&nacb_z),
            "a Demo-era channel becomes the northern vertical"
        );

        app.core.state.workspace.helicorder = Some(yulb.clone());
        app.core.drop_unavailable_channels(&listing, now);
        assert_eq!(app.core.state.workspace.helicorder.as_ref(), Some(&yulb));

        app.core.state.workspace.helicorder = None;
        app.core.drop_unavailable_channels(&listing, now);
        assert_eq!(app.core.state.workspace.helicorder.as_ref(), Some(&nacb_z));

        let other = Nslc::new("XX", "TEST", "", "BHZ");
        app.core.state.workspace.helicorder = Some(other.clone());
        app.core.drop_unavailable_channels(&listing, now);
        assert_eq!(
            app.core.state.workspace.helicorder.as_ref(),
            Some(&other),
            "a network the listing does not cover is left alone"
        );
    }

    #[test]
    fn helicorder_backfill_asks_only_for_the_gaps_and_keeps_the_span() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        app.core.config.data.retention_s = 60.0;
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.helicorder = Some(z.clone());
        let held = now - 1800.0;
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), held, 20.0, vec![1.0; 4000]),
            true,
            now,
        );
        app.core.backfill_helicorder(now);
        let windows: Vec<TimeWindow> = b
            .take_sent()
            .into_iter()
            .map(|c| match c {
                Command::FetchWaveforms { window, nslcs, .. } => {
                    assert_eq!(nslcs, vec![z.clone()]);
                    window
                }
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert!(!windows.is_empty(), "the empty hour is requested");
        let inside = held + 50.0;
        assert!(
            windows
                .iter()
                .all(|w| !w.contains(inside) && w.end <= now + 1e-6),
            "held data and the future stay out: {windows:?}"
        );
        let keep = app.core.config.data.helicorder_keep_s();
        assert!(keep >= 3600.0);
        app.core.prepare(&egui::Context::default(), now);
        assert!(app.core.state.streams.retention_s() >= keep);
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - (keep - 100.0), 20.0, vec![1.0; 20]),
            true,
            now,
        );
        let oldest = app.core.state.streams.live(&z).and_then(|buf| buf.start());
        assert!(
            oldest.is_some_and(|s| s <= now - (keep - 100.0) + 1.0),
            "a sample older than the 60 s setting survives: {oldest:?}"
        );
        app.core.backfill_helicorder(now);
        assert!(
            b.take_sent()
                .iter()
                .all(|c| !matches!(c, Command::FetchWaveforms { .. })),
            "a gap already in flight is not asked again"
        );
        let id = app.core.heli_fetches[0].id;
        b.push(Message::Error {
            id: Some(id),
            text: "nope".into(),
        });
        app.core.prepare(&egui::Context::default(), now);
        app.core.backfill_helicorder(now);
        assert!(
            b.take_sent()
                .iter()
                .any(|c| matches!(c, Command::FetchWaveforms { .. })),
            "a failed gap is requested again"
        );
    }

    fn wave_windows(cmds: &[Command]) -> Vec<TimeWindow> {
        cmds.iter()
            .filter_map(|c| match c {
                Command::FetchWaveforms { window, .. } => Some(*window),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn panning_back_requests_only_the_gap_and_stops_at_now() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        // Held [now-40, now-10). The view reaches back to now-100 and also past the clock.
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - 40.0, 20.0, vec![1.0; 600]),
            true,
            now,
        );
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(now - 100.0, now + 90.0));
        app.core.backfill_views(now);
        let windows = wave_windows(&b.take_sent());
        assert!(!windows.is_empty(), "the gap is requested");
        let held = now - 25.0;
        assert!(
            windows
                .iter()
                .all(|w| !w.contains(held) && w.end <= now + 1e-6),
            "held samples and the future stay out: {windows:?}"
        );
        assert!(
            windows.iter().any(|w| w.contains(now - 80.0)),
            "the empty stretch is requested: {windows:?}"
        );
    }

    #[test]
    fn a_window_split_between_archive_and_live_is_drawn_whole() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        // The right part streamed live; the left part was fetched into the archive
        // buffer while the view lay entirely in the past.
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - 100.0, 20.0, vec![1.0; 2000]),
            true,
            now,
        );
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - 300.0, 20.0, vec![2.0; 4000]),
            false,
            now,
        );
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(now - 300.0, now));
        app.core.backfill_views(now);
        let shown = app
            .core
            .state
            .streams
            .display_buffer(&z, now - 300.0, now)
            .unwrap();
        assert_eq!(shown.total_samples(), 6000, "both halves are drawn");
        assert_eq!(shown.segments().len(), 1);
        assert!(
            wave_windows(&b.take_sent()).is_empty(),
            "everything is held, so nothing is requested"
        );
    }

    #[test]
    fn a_long_span_is_chunked_and_known_empty_is_not_refetched() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        app.core.config.data.retention_s = 60.0;
        app.core.config.data.helicorder_hours = 0.0;
        app.core.config.data.helicorder_row_minutes = 0.0;
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(now - 4860.0, now));
        app.core.backfill_views(now);
        let first = wave_windows(&b.take_sent());
        assert_eq!(first.len(), crate::state::streams::ARCHIVE_CONCURRENCY);
        assert!(
            first
                .iter()
                .all(|w| w.duration() <= 600.0 + 1e-6 && w.end <= now + 1e-6)
        );
        assert!((first[0].start - (now - 4860.0)).abs() < 1e-3);
        assert!(first.windows(2).all(|w| w[0].end <= w[1].start + 1e-3));
        // The archive has none of it.
        let ids: Vec<u64> = app.core.wave_fetches.iter().map(|f| f.id).collect();
        for id in ids {
            b.push(Message::Done { id });
        }
        app.core.prepare(&egui::Context::default(), now);
        assert!(app.core.archive_in_flight() == 0);
        assert!(!app.core.archive_misses(&z).is_empty());
        app.core.backfill_views(now + 1.0);
        let second = wave_windows(&b.take_sent());
        assert!(
            second.iter().all(|w| w.start >= now - 4860.0 + 600.0 - 1.0),
            "the known-empty chunks are not asked again: {second:?}"
        );
        assert!(!second.is_empty(), "the next chunks are asked");
    }

    #[test]
    fn visible_retention_keeps_a_sample_older_than_the_setting() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        app.core.config.data.retention_s = 60.0;
        app.core.config.data.helicorder_hours = 0.0;
        app.core.config.data.helicorder_row_minutes = 0.0;
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(now - 4860.0, now));
        app.core.prepare(&egui::Context::default(), now);
        assert!(app.core.state.streams.retention_s() >= 4860.0);
        let id = app.core.wave_fetches[0].id;
        b.push(Message::Traces {
            id: Some(id),
            live: false,
            traces: vec![qn_core::Trace::new(
                z.clone(),
                now - 4800.0,
                20.0,
                vec![1.0; 20],
            )],
        });
        b.push(Message::Done { id });
        app.core.prepare(&egui::Context::default(), now);
        // Recent samples make the buffer span the whole hour, which a 60 s ring would trim.
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - 1.0, 20.0, vec![1.0; 20]),
            true,
            now,
        );
        let oldest = app.core.state.streams.live(&z).and_then(|buf| buf.start());
        assert!(
            oldest.is_some_and(|s| s <= now - 4800.0 + 1.0),
            "the visible hour stays: {oldest:?}"
        );
    }

    #[test]
    fn archive_scans_wait_for_the_debounce() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        app.core.prepare(&egui::Context::default(), now);
        b.take_sent();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z];
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(now - 400.0, now - 100.0));
        app.core.prepare(&egui::Context::default(), now);
        assert!(
            wave_windows(&b.take_sent()).is_empty(),
            "a second scan inside 300 ms sends nothing"
        );
        app.core.prepare(&egui::Context::default(), now + 0.3);
        let windows = wave_windows(&b.take_sent());
        assert_eq!(windows.len(), 1);
        assert!(windows[0].end <= now + 1e-6);
    }

    #[test]
    fn a_failed_archive_fetch_is_retried_and_an_empty_one_is_not() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        let window = TimeWindow::new(now - 3.0 * 86400.0, now - 3.0 * 86400.0 + 150.0);
        app.core.state.workspace.active_mut().window = ViewWindow::Fixed(window);
        app.core.backfill_views(now);
        b.take_sent();
        let id = app.core.wave_fetches[0].id;
        b.push(Message::Error {
            id: Some(id),
            text: "timeout".into(),
        });
        app.core.prepare(&egui::Context::default(), now);
        assert!(app.core.archive_misses(&z).is_empty());
        app.core.backfill_views(now + 1.0);
        assert_eq!(wave_windows(&b.take_sent()).len(), 1, "an error is retried");
        let id = app.core.wave_fetches[0].id;
        b.push(Message::Done { id });
        app.core.prepare(&egui::Context::default(), now + 1.0);
        assert!(!app.core.archive_misses(&z).is_empty());
        app.core.backfill_views(now + 2.0);
        assert!(
            wave_windows(&b.take_sent()).is_empty(),
            "a known-empty window is not asked again"
        );
    }

    /// Mock FDSN dataselect. Replies come from `answer`; every request body is kept.
    struct ArchiveServer {
        base: String,
        seen: Arc<Mutex<Vec<String>>>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for ArchiveServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    fn archive_server(answer: impl Fn(&str) -> (u16, Vec<u8>) + Send + 'static) -> ArchiveServer {
        use std::io::{Read, Write};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen_t = Arc::clone(&seen);
        let stop_t = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            while !stop_t.load(Ordering::Relaxed) {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(15));
                        continue;
                    }
                    Err(_) => break,
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let mut req = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break req.len(),
                        Ok(n) => req.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&req[..head_end.min(req.len())]).to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|v| v.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while req.len() < head_end + len {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => req.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&req).into_owned();
                let (status, body) = answer(&text);
                seen_t.lock().unwrap().push(text);
                let header = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/vnd.fdsn.mseed\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        ArchiveServer {
            base,
            seen,
            stop,
            thread: Some(thread),
        }
    }

    fn app_on_archive(base: &str, now: f64) -> App {
        let mut config = Config::default();
        config.general.auto_connect = false;
        let p = crate::backend::FdsnProvider {
            name: "MockFDSN".into(),
            base_url: base.into(),
            station: true,
            dataselect: true,
            event: true,
        };
        config.sources.fdsn.insert(0, p.clone());
        config.sources.active = DataSource::Fdsn(p.clone()).key();
        config.sources.waveform_provider = p.name.clone();
        let backend = crate::backend::real::RealBackend::spawn(crate::backend::real::RealConfig {
            fdsn_timeout: std::time::Duration::from_secs(5),
            ..crate::backend::real::RealConfig::default()
        });
        App::new(config, Box::new(backend), AppOptions::default()).with_clock(Arc::new(move || now))
    }

    fn pump_archive(app: &mut App, now: f64) {
        let start = std::time::Instant::now();
        while app.core.archive_in_flight() > 0 && start.elapsed().as_secs_f64() < 8.0 {
            app.core.prepare(&egui::Context::default(), now);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    #[test]
    fn mock_archive_fills_only_the_panned_gap_and_never_asks_past_now() {
        const NOW: f64 = 1_700_000_000.0;
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        let gap = qn_core::Trace::new(z.clone(), NOW - 100.0, 20.0, vec![250.0; 1200]);
        let bytes =
            qn_mseed::write_traces(std::slice::from_ref(&gap), qn_mseed::Encoding::Steim2, 512)
                .unwrap();
        let gap_start = qn_core::time::format_fdsn(NOW - 100.0);
        let bytes = Arc::new(bytes);
        let bytes_t = Arc::clone(&bytes);
        let start_t = gap_start.clone();
        let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let server = archive_server(move |req| {
            if req.contains(&start_t) && !once.swap(true, std::sync::atomic::Ordering::Relaxed) {
                (200, bytes_t.as_ref().clone())
            } else {
                (204, Vec::new())
            }
        });
        let mut app = app_on_archive(&server.base, NOW);
        app.core.state.workspace.active_mut().channels = vec![z.clone()];
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), NOW - 40.0, 20.0, vec![1.0; 600]),
            true,
            NOW,
        );
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(NOW - 100.0, NOW - 10.0));
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        let seen = server.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "one request for the gap: {seen:?}");
        assert!(seen[0].contains(&gap_start), "gap start: {}", seen[0]);
        assert!(
            seen[0].contains(&qn_core::time::format_fdsn(NOW - 40.0)),
            "gap end: {}",
            seen[0]
        );
        assert!(
            !seen[0].contains(&qn_core::time::format_fdsn(NOW - 25.0)),
            "held samples are not requested: {}",
            seen[0]
        );
        let start = app.core.state.streams.live(&z).and_then(|b| b.start());
        assert!(
            start.is_some_and(|s| s <= NOW - 100.0 + 1.0),
            "the reply lands in the buffer: {start:?}"
        );
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        assert_eq!(
            server.seen.lock().unwrap().len(),
            1,
            "data already held is not fetched again"
        );
        // A window drawn past the clock is clamped to now (a fixed window that
        // ends in the future slides back so its end is the clock).
        app.core.state.workspace.active_mut().window =
            ViewWindow::Fixed(TimeWindow::new(NOW - 30.0, NOW + 90.0));
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        let seen = server.seen.lock().unwrap().clone();
        assert!(seen.len() > 1, "the uncovered tail is asked: {seen:?}");
        let now_s = qn_core::time::format_fdsn(NOW);
        let future = qn_core::time::format_fdsn(NOW + 90.0);
        assert!(
            seen.iter().any(|r| r.contains(&now_s)),
            "a request ends at now: {seen:?}"
        );
        assert!(
            seen.iter().all(|r| !r.contains(&future)),
            "nothing past now: {seen:?}"
        );
        let n = seen.len();
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        assert_eq!(
            server.seen.lock().unwrap().len(),
            n,
            "held data and the empty tail are not asked again"
        );
    }

    #[test]
    fn mock_archive_fetches_a_catalog_event_and_again_after_restart() {
        const NOW: f64 = 1_700_000_000.0;
        let when = NOW - 3.0 * 86400.0;
        let server = archive_server(|_| (204, Vec::new()));
        let mut app = app_on_archive(&server.base, NOW);
        for s in crate::backend::fixture_bh_stations() {
            app.core.state.stations.insert(s.id.clone(), s);
        }
        let entry = crate::backend::CatalogEntry {
            id: "ev-old".into(),
            time: when,
            lat: 23.97,
            lon: 121.6,
            depth_km: 15.0,
            magnitude: Some(4.2),
            mag_type: Some("ML".into()),
            region: "Hualien".into(),
            provider: "Demo".into(),
        };
        let provider = app.core.config.sources.waveform_fdsn().unwrap().clone();
        // The catalog one-shot is not sent. The view's on-demand fetch is the request.
        let _one_shot = app.core.state.cmd_load_catalog_event(
            &entry,
            DataSource::Fdsn(provider),
            crate::backend::VelocityModelChoice::default(),
            1,
            30.0,
            120.0,
            NOW,
        );
        let window = app.core.state.workspace.active().unwrap().window;
        let channels = app.core.state.workspace.active().unwrap().channels.clone();
        assert!(!channels.is_empty());
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        let seen = server.seen.lock().unwrap().clone();
        assert_eq!(
            seen.len(),
            1,
            "the three-day-old window is fetched: {seen:?}"
        );
        assert!(
            seen[0].contains(&qn_core::time::format_fdsn(when - 30.0)),
            "window start: {}",
            seen[0]
        );
        assert!(
            seen[0].contains(&qn_core::time::format_fdsn(when + 120.0)),
            "window end: {}",
            seen[0]
        );
        assert!(
            !seen[0].contains(&qn_core::time::format_fdsn(NOW)),
            "the request stays on the event: {}",
            seen[0]
        );
        assert!(!app.core.archive_misses(&channels[0]).is_empty());
        app.core.backfill_views(NOW + 1.0);
        pump_archive(&mut app, NOW + 1.0);
        assert_eq!(
            server.seen.lock().unwrap().len(),
            1,
            "an empty archive answer is not fetched again"
        );
        drop(app);
        // A restarted app keeps the view and has an empty cache, so it asks again.
        let mut app = app_on_archive(&server.base, NOW);
        app.core.state.workspace.active_mut().channels = channels;
        app.core.state.workspace.active_mut().window = window;
        app.core.backfill_views(NOW);
        pump_archive(&mut app, NOW);
        assert_eq!(
            server.seen.lock().unwrap().len(),
            2,
            "restarting fetches the window again"
        );
    }

    #[test]
    fn an_armed_pick_tool_places_a_pick_through_undo() {
        let mut app = app_with(NullBackend::new());
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        let id = app.core.state.workspace.active().unwrap().id;
        app.core.ui.pick_tool = crate::ui::PickTool::P;
        let out = crate::ui::waveview::WaveViewOutput {
            clicked_channel: Some(z.clone()),
            clicked_time: Some(now - 3.0),
            ..Default::default()
        };
        crate::ui::waveview::apply_output(
            &mut app.core,
            id,
            std::slice::from_ref(&z),
            &[],
            out,
            now,
            now,
        );
        assert_eq!(app.core.state.event.picks.len(), 1);
        assert_eq!(app.core.state.event.picks[0].phase, Phase::P);
        assert!((app.core.state.event.picks[0].time - (now - 3.0)).abs() < 1e-6);
        assert!(app.core.state.undo());
        assert!(app.core.state.event.picks.is_empty());
    }

    #[test]
    fn analyze_this_window_keeps_the_channels_and_ends_at_now() {
        let mut app = app_with(NullBackend::new());
        let now = app.core.now();
        let z = Nslc::new("TW", "YULB", "", "BHZ");
        let e = Nslc::new("TW", "YULB", "", "BHE");
        app.core
            .state
            .workspace
            .open_channels(&[z.clone(), e.clone()]);
        let id = app.core.state.workspace.active().unwrap().id;
        crate::ui::clean::analyze_visible(&mut app.core, id, now);
        assert_eq!(
            app.core.config.layout.workspace,
            crate::config::WorkspaceMode::Analyze
        );
        assert!(app.core.state.event.picks.is_empty());
        assert!(app.core.state.event.origin.is_none());
        let v = app.core.state.workspace.active().unwrap();
        assert!(v.channels.contains(&z) && v.channels.contains(&e));
        let w = v.resolve(now);
        assert!((w.end - now).abs() < 1e-6, "the frozen window ends at now");
        assert!(w.start < now);
        // A range that would run past the clock is shifted back, span kept.
        let before = app.core.state.workspace.views.len();
        crate::ui::clean::analyze_range(
            &mut app.core,
            id,
            TimeWindow::new(now - 50.0, now + 100.0),
            now,
        );
        assert_eq!(app.core.state.workspace.views.len(), before + 1);
        let w = app.core.state.workspace.active().unwrap().resolve(now);
        assert!((w.end - now).abs() < 1e-6);
        assert!((w.duration() - 150.0).abs() < 1e-6);
    }

    #[test]
    fn live_window_ends_at_the_clock_even_when_samples_are_ahead() {
        use std::sync::Mutex;
        let clock = Arc::new(Mutex::new(1_700_000_000.0));
        let c = clock.clone();
        let mut config = Config::default();
        config.general.auto_connect = false;
        let mut app = App::new(config, Box::new(NullBackend::new()), AppOptions::default())
            .with_clock(Arc::new(move || *c.lock().unwrap()));
        let nslc = Nslc::new("TW", "YULB", "", "BHZ");
        app.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&nslc));
        let now = *clock.lock().unwrap();
        // 25 s at 20 Hz starting 20 s ago: the trace ends 5 s in the future.
        app.core.state.streams.insert(
            qn_core::Trace::new(nslc, now - 20.0, 20.0, vec![1.0; 500]),
            true,
            now,
        );
        let edge = |app: &App| {
            let now = app.core.now();
            app.core
                .state
                .workspace
                .active()
                .unwrap()
                .resolve(app.core.live_end(now))
                .end
        };
        assert!((edge(&app) - now).abs() < 1e-6);
        let ctx = egui::Context::default();
        let now = app.core.now();
        app.core.prepare(&ctx, now);
        assert!(
            (edge(&app) - now).abs() < 1e-6,
            "the edge is the clock, not a lag behind the samples"
        );
        *clock.lock().unwrap() += 10.0;
        let later = app.core.now();
        assert!((edge(&app) - later).abs() < 1e-6);
        assert!((later - now - 10.0).abs() < 1e-6);
    }

    #[test]
    fn analyzing_a_recent_event_ends_at_now() {
        let mut app = app_with(NullBackend::new());
        let now = app.core.now();
        app.core.state.event.upsert_pick(Pick::manual(
            Nslc::new("TW", "YULB", "", "BHZ"),
            Phase::P,
            now - 5.0,
        ));
        crate::ui::clean::set_mode(&mut app.core, crate::config::WorkspaceMode::Analyze, now);
        let w = app.core.state.workspace.active().unwrap().resolve(now);
        assert!((w.end - now).abs() < 1e-6, "{w:?}");
        assert!(w.start < now);
        app.core.run_action(Action::PanRight, now);
        let w = app.core.state.workspace.active().unwrap().resolve(now);
        assert!(w.end <= now + 1e-6, "pan right {w:?}");
    }

    #[test]
    fn view_actions() {
        let mut app = app_with(NullBackend::new());
        let now = app.core.now();
        let span = |app: &App| {
            app.core
                .state
                .workspace
                .active()
                .unwrap()
                .resolve(now)
                .duration()
        };
        let s0 = span(&app);
        app.core.run_action(Action::ZoomIn, now);
        assert!((span(&app) - s0 / 2.0).abs() < 1e-6);
        app.core.run_action(Action::PanLeft, now);
        assert!(!app.core.state.workspace.active().unwrap().is_live());
        app.core.run_action(Action::FollowLive, now);
        assert!(app.core.state.workspace.active().unwrap().is_live());
        let n = app.core.state.workspace.views.len();
        app.core.run_action(Action::NewWaveView, now);
        assert_eq!(app.core.state.workspace.views.len(), n + 1);
        app.core.run_action(Action::ToggleTheme, now);
        assert_eq!(app.core.config.appearance.theme, ThemeMode::Light);
        app.core.run_action(Action::ToggleTheme, now);
        assert_eq!(
            app.core.config.appearance.theme,
            ThemeMode::System,
            "the shortcut keeps System in the cycle"
        );
        app.core.run_action(Action::ToggleTheme, now);
        assert_eq!(app.core.config.appearance.theme, ThemeMode::Dark);
        app.core.run_action(Action::CycleLanguage, now);
        assert_eq!(app.core.config.general.language, Lang::ZhTw);
    }

    #[test]
    fn config_and_layout_persist_across_restarts() {
        let dir = std::env::temp_dir().join(format!("qn-app-persist-{}", std::process::id()));
        let path = dir.join("config.toml");
        let options = AppOptions {
            config_path: Some(path.clone()),
            ..Default::default()
        };
        let mut config = Config::default();
        config.general.auto_connect = false;
        let mut app = App::new(config, Box::new(NullBackend::new()), options.clone());
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        app.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        let second = app.core.state.workspace.new_view(
            "Second".into(),
            vec![],
            ViewWindow::Live { span_s: 30.0 },
        );
        crate::ui::focus_pane(&mut app.tree, Pane::Waves(second));
        app.core.config.general.language = Lang::Ja;
        app.save();
        assert!(path.exists() && Config::layout_path(&path).exists());
        let config = Config::load(&path).unwrap();
        assert_eq!(config.general.language, Lang::Ja);
        let app = App::new(config, Box::new(NullBackend::new()), options);
        let ws = &app.core.state.workspace;
        assert_eq!(ws.views.len(), 2);
        assert_eq!(ws.views[0].channels, vec![z]);
        assert!(app.tree.tiles.find_pane(&Pane::Waves(second)).is_some());
        i18n::set_language(Lang::En);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backend_is_told_the_source_and_settings() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let ctx = egui::Context::default();
        let now = app.core.now();
        app.core.prepare(&ctx, now);
        let sent = b.take_sent();
        assert!(sent.contains(&Command::SetActiveSource {
            source: DataSource::SeedLink(crate::backend::taiwan_seedlink())
        }));
        assert!(sent.iter().any(|c| matches!(c, Command::Configure(s)
            if s.metadata_provider.as_ref().is_some_and(|p| p.name == "EarthScope"))));
        app.core.prepare(&ctx, now);
        assert!(b.take_sent().is_empty(), "nothing changed");
        app.core.config.data.resp_dir = Some("/data/resp".into());
        app.core
            .config
            .sources
            .seedlink
            .push(crate::backend::SeedLinkServer {
                name: "Other".into(),
                host: "example.org".into(),
                port: 18000,
            });
        app.core.config.sources.active = "seedlink:Other".into();
        app.core.prepare(&ctx, now);
        let sent = b.take_sent();
        assert!(sent.iter().any(|c| matches!(c, Command::Configure(s)
            if s.resp_dir.as_deref() == Some(std::path::Path::new("/data/resp")))));
        assert!(sent.iter().any(|c| matches!(
            c,
            Command::SetActiveSource {
                source: DataSource::SeedLink(s)
            } if s.name == "Other"
        )));
    }

    #[test]
    fn opening_seedlink_channels_streams_and_backfills() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let anmo = Nslc::new("IU", "ANMO", "00", "BHZ");
        app.core.open_channels(vec![anmo.clone()], now);
        let sent = b.take_sent();
        assert!(
            matches!(&sent[0], Command::Connect { source: DataSource::SeedLink(_), streams } if streams == &vec![anmo.clone()])
        );
        let Command::FetchWaveforms {
            id,
            source: DataSource::Fdsn(p),
            nslcs,
            window,
        } = &sent[1]
        else {
            panic!("{sent:?}")
        };
        assert_eq!(p.name, "EarthScope");
        assert_eq!(nslcs, &vec![anmo.clone()]);
        assert!((window.duration() - 120.0).abs() < 1e-6);
        assert_eq!(
            app.core.state.pending.get(id),
            Some(&crate::state::Pending::Backfill)
        );
        // Connected: subscribe; channels whose live data covers the window are not refetched.
        app.core.state.connections.insert(
            crate::backend::TAIWAN_SOURCE_NAME.into(),
            ConnectionStatus::Connected,
        );
        app.core.state.streams.insert(
            qn_core::Trace::new(anmo.clone(), now - 500.0, 20.0, vec![0.0; 10_000]),
            true,
            now,
        );
        let cola = Nslc::new("IU", "COLA", "00", "BHZ");
        app.core
            .open_channels(vec![anmo.clone(), cola.clone()], now);
        let sent = b.take_sent();
        assert!(matches!(&sent[0], Command::Subscribe { .. }));
        assert!(
            matches!(&sent[1], Command::FetchWaveforms { nslcs, .. } if nslcs == &vec![cola.clone()])
        );
        // Backfill off: no fetch.
        app.core.config.data.backfill = false;
        app.core
            .open_channels(vec![Nslc::new("IU", "TATO", "00", "BHZ")], now);
        assert_eq!(b.take_sent().len(), 1);
    }

    #[test]
    fn pipeline_commands_carry_the_data() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = app.core.now();
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        let e = Nslc::new("TW", "HWA", "", "HHE");
        for n in [&z, &e] {
            app.core.state.streams.insert(
                qn_core::Trace::new(n.clone(), now - 100.0, 100.0, vec![0.0; 10_000]),
                false,
                now,
            );
        }
        // The view shows only HHZ; the picker gets both components.
        app.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        app.core.run_action(Action::AutoPick, now);
        app.core.run_action(Action::AutoLocate, now);
        app.core
            .state
            .event
            .upsert_pick(Pick::manual(z.clone(), Phase::P, now - 50.0));
        app.core.run_action(Action::Magnitude, now);
        let sent = b.take_sent();
        let n_traces = |c: &Command| match c {
            Command::AutoPick { traces, .. }
            | Command::AutoLocate { traces, .. }
            | Command::ComputeMagnitudes { traces, .. } => traces.len(),
            _ => usize::MAX,
        };
        assert_eq!(sent.iter().map(n_traces).collect::<Vec<_>>(), vec![2, 2, 2]);
        assert!(
            matches!(&sent[2], Command::ComputeMagnitudes { kinds, .. } if kinds.contains(&MagType::Mw))
        );
    }

    #[test]
    fn quitting_with_unsaved_picks_asks_first() {
        let mut app = app_with(NullBackend::new());
        assert!(app.on_close_requested(), "nothing to lose");
        let mut app = app_with(NullBackend::new());
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        app.core
            .state
            .edit(crate::state::picking::PickEdit::Upsert(Pick::manual(
                z,
                Phase::P,
                1.0,
            )));
        assert!(!app.on_close_requested());
        assert!(app.core.ui.confirm_quit);
        app.core.quit = true; // "Quit without saving"
        assert!(app.on_close_requested());
    }

    #[test]
    fn connecting_replaces_the_previous_source() {
        let b = NullBackend::new();
        let mut app = app_with(b.clone());
        let now = 1_700_000_000.0;
        app.core.state.connections.insert(
            crate::backend::TAIWAN_SOURCE_NAME.into(),
            ConnectionStatus::Connected,
        );
        let z = Nslc::new("TW", "HWA", "", "HHZ");
        app.core.state.streams.insert(
            qn_core::Trace::new(z.clone(), now - 10.0, 100.0, vec![1.0; 100]),
            true,
            now,
        );
        app.core
            .config
            .sources
            .seedlink
            .push(crate::backend::SeedLinkServer {
                name: "Other".into(),
                host: "example.org".into(),
                port: 18000,
            });
        app.core.config.sources.active = "seedlink:Other".into();
        app.core
            .state
            .workspace
            .open_channels(std::slice::from_ref(&z));
        app.core.run_action(Action::Connect, now);
        let sent = b.take_sent();
        assert!(
            sent.iter().any(|c| matches!(c, Command::Disconnect { source_name } if source_name == crate::backend::TAIWAN_SOURCE_NAME)),
            "the previous source is disconnected: {sent:?}"
        );
        assert!(
            sent.iter()
                .any(|c| matches!(c, Command::Connect { source, .. } if source.name() == "Other")),
            "the new source connects: {sent:?}"
        );
        assert!(app.core.state.streams.has_data(&z), "buffers are kept");
    }

    #[test]
    fn one_modal_at_a_time() {
        let mut app = app_with(NullBackend::new());
        let now = 1_700_000_000.0;
        app.core.run_action(Action::OpenSettings, now);
        app.core.run_action(Action::OpenPalette, now);
        assert!(app.core.ui.settings_open);
        assert!(
            !app.core.ui.palette.open,
            "the palette does not cover Settings"
        );
        app.core.run_action(Action::About, now);
        assert!(app.core.ui.about_open);
        assert!(!app.core.ui.settings_open);
        app.core.run_action(Action::OpenSettings, now);
        assert!(app.core.ui.settings_open);
        assert!(!app.core.ui.about_open);
        assert!(!app.core.ui.palette.open);
    }

    #[test]
    fn analyze_does_not_follow_live() {
        use crate::config::{LayoutMode, WorkspaceMode};
        let mut app = app_with(NullBackend::new());
        let now = 1_700_000_000.0;
        app.core.config.layout.mode = LayoutMode::Clean;
        app.core.state.event.upsert_pick(Pick::manual(
            Nslc::new("TW", "HWA", "", "HHZ"),
            Phase::P,
            now - 80.0,
        ));
        crate::ui::clean::set_mode(&mut app.core, WorkspaceMode::Analyze, now);
        assert!(!app.core.state.workspace.active().unwrap().is_live());
        app.core.run_action(Action::FollowLive, now);
        assert!(
            !app.core.state.workspace.active().unwrap().is_live(),
            "Analyze stays on the event window"
        );
        crate::ui::clean::set_mode(&mut app.core, WorkspaceMode::Monitor, now);
        assert!(app.core.state.workspace.views[0].is_live());
    }
}
