//! Application state and the pure reducer.
//!
//! [`apply`] folds a backend [`Message`] into [`AppState`] and returns follow-up
//! [`Command`]s (e.g. theoretical arrivals after a new origin). The `cmd_*` helpers
//! build commands with fresh request ids and register their progress. Nothing here
//! touches the UI or the clock: `now` is always passed in, so everything is testable.

pub mod notify;
pub mod picking;
pub mod streams;
pub mod undo;
pub mod workspace;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use qn_core::{
    Epoch, Event, Hypocenter, MagType, Nslc, Origin, Station, StationId, Trace, TraceBuffer,
};

use crate::backend::{
    CatalogEntry, Command, ConnectionStatus, DataSource, EventQuery, ExportFormat, FilterSettings,
    LinkStats, LocateOptions, LogLevel, Message, PickMethod, PickParams, RequestId, RescanInput,
    SpectrogramGrid, SpectrogramParams, StationQuery, TableStatus, TheoreticalArrival, TimeWindow,
    VelocityModelChoice,
};
use crate::i18n::{tr, tr_args};
use notify::{Notifications, ProgressEntry};
use picking::PickEdit;
use streams::StreamStore;
use undo::UndoStack;
use workspace::{ViewId, ViewWindow, Workspace};

/// Display-filtered data of one channel.
#[derive(Clone, Debug)]
pub struct FilteredData {
    /// The filter that produced it.
    pub filter: FilterSettings,
    /// Filtered data (a window, then live packets appended while the filter runs live).
    pub buffer: TraceBuffer,
}

/// An in-flight spectrogram request for one wave view.
#[derive(Clone, Debug, PartialEq)]
pub struct SpectrogramPending {
    /// Request id (matched against [`Message::Spectrogram`] and [`Message::Error`]).
    pub id: RequestId,
    /// Channel being computed.
    pub nslc: Nslc,
    /// Window the grid is being computed for.
    pub window: TimeWindow,
    /// When the request was sent.
    pub sent_at: Epoch,
}

/// The spectrogram last computed for one view, and the window it covers.
///
/// `t0`/`t1` are the window that was requested, not the FFT column edges: those sit
/// inside the window, so comparing columns to the visible span would look like a gap.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewSpectrogram {
    /// Grid.
    pub grid: SpectrogramGrid,
    /// Start of the requested window.
    pub t0: Epoch,
    /// End of the requested window.
    pub t1: Epoch,
    /// Length of the requested window, s.
    pub window_len: f64,
}

/// What a pending request was for (to interpret its reply).
#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    /// Saving the event to this file.
    SaveEvent(PathBuf),
    /// Exporting.
    Export(PathBuf),
    /// History for channels being streamed: the data joins their live buffers.
    Backfill,
    /// Building 3-D travel-time tables.
    Tables,
    /// Any other request.
    Other,
}

/// Everything the UI shows, independent of egui.
#[derive(Debug)]
pub struct AppState {
    /// Views and selection.
    pub workspace: Workspace,
    /// Waveform data.
    pub streams: StreamStore,
    /// Known stations.
    pub stations: BTreeMap<StationId, Station>,
    /// Which source listed each station.
    pub station_sources: BTreeMap<StationId, String>,
    /// The event being worked on.
    pub event: Event,
    /// Whether the event changed since it was saved/loaded.
    pub event_dirty: bool,
    /// File the event was loaded from or saved to.
    pub event_path: Option<PathBuf>,
    /// Predicted arrivals for the current origin.
    pub theoretical: Vec<TheoreticalArrival>,
    /// The last catalog listing.
    pub catalog: Vec<CatalogEntry>,
    /// Id of the catalog entry loaded as the current event.
    pub selected_catalog: Option<String>,
    /// Connection state per source name.
    pub connections: BTreeMap<String, ConnectionStatus>,
    /// Toasts and log.
    pub notify: Notifications,
    /// Pick undo/redo.
    pub undo: UndoStack,
    /// In-flight requests.
    pub progress: BTreeMap<RequestId, ProgressEntry>,
    /// What each in-flight request is for.
    pub pending: BTreeMap<RequestId, Pending>,
    /// Spectrograms per channel (the latest reply, whichever view asked).
    pub spectrograms: HashMap<Nslc, SpectrogramGrid>,
    /// Last spectrogram computed for each view and channel. Kept on screen while a refresh is in flight.
    pub view_spectrograms: HashMap<(ViewId, Nslc), ViewSpectrogram>,
    /// At most one spectrogram request in flight per channel of a view.
    pub spectrogram_pending: HashMap<(ViewId, Nslc), SpectrogramPending>,
    /// Display-filtered data per channel.
    pub filtered: HashMap<Nslc, FilteredData>,
    /// Link statistics per real-time source.
    pub link_stats: BTreeMap<String, LinkStats>,
    /// Background 3-D travel-time table builds.
    pub tables: TableStatus,
    /// Other events the last automatic location found (the best one is the current event).
    pub other_events: Vec<Event>,
    /// Velocity model of the last location (used for theoretical arrivals).
    pub model: VelocityModelChoice,
    /// The last auto-pick associated no event. The inspector says so until the next
    /// auto-pick, a loaded event, or a cleared one.
    pub autopick_miss: bool,
    /// Picks the last associated auto-pick dropped. `None` before that.
    pub autopick_rejected: Option<usize>,
    /// Grid hypocentre of the last associated event. The next location tries it first.
    pub locate_start: Option<Hypocenter>,
    next_id: RequestId,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(3600.0)
    }
}

impl AppState {
    /// An empty state keeping `retention_s` of live data.
    pub fn new(retention_s: f64) -> Self {
        Self {
            workspace: Workspace::default(),
            streams: StreamStore::new(retention_s),
            stations: BTreeMap::new(),
            station_sources: BTreeMap::new(),
            event: Event::default(),
            event_dirty: false,
            event_path: None,
            theoretical: Vec::new(),
            catalog: Vec::new(),
            selected_catalog: None,
            connections: BTreeMap::new(),
            notify: Notifications::default(),
            undo: UndoStack::default(),
            progress: BTreeMap::new(),
            pending: BTreeMap::new(),
            spectrograms: HashMap::new(),
            view_spectrograms: HashMap::new(),
            spectrogram_pending: HashMap::new(),
            filtered: HashMap::new(),
            link_stats: BTreeMap::new(),
            tables: TableStatus::default(),
            other_events: Vec::new(),
            model: VelocityModelChoice::default(),
            autopick_miss: false,
            autopick_rejected: None,
            locate_start: None,
            next_id: 1,
        }
    }

    /// A fresh request id.
    pub fn next_id(&mut self) -> RequestId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Registers progress for a command that has an id (call for every command sent).
    pub fn track(&mut self, cmd: &Command, now: Epoch) {
        if let Some(id) = cmd.id() {
            self.progress.insert(
                id,
                ProgressEntry {
                    label: cmd.i18n_key().to_string(),
                    fraction: None,
                    started: now,
                },
            );
            let pending = match cmd {
                Command::SaveEvent { path, .. } => Pending::SaveEvent(path.clone()),
                Command::Export { path, .. } => Pending::Export(path.clone()),
                Command::BuildTables { .. } => Pending::Tables,
                _ => Pending::Other,
            };
            self.pending.insert(id, pending);
        }
    }

    /// Whether any request is in flight.
    pub fn busy(&self) -> bool {
        !self.progress.is_empty()
    }

    /// Whether a source is connected.
    pub fn is_connected(&self, source_name: &str) -> bool {
        self.connections.get(source_name) == Some(&ConnectionStatus::Connected)
    }

    /// Applies a pick edit with undo; returns whether anything changed.
    pub fn edit(&mut self, edit: PickEdit) -> bool {
        let before = self.event.picks.clone();
        if edit.apply(&mut self.event) {
            self.undo.record(before);
            self.event_dirty = true;
            true
        } else {
            false
        }
    }

    /// Undoes the last pick edit.
    pub fn undo(&mut self) -> bool {
        let done = self.undo.undo(&mut self.event.picks);
        self.event_dirty |= done;
        done
    }

    /// Redoes the last undone pick edit.
    pub fn redo(&mut self) -> bool {
        let done = self.undo.redo(&mut self.event.picks);
        self.event_dirty |= done;
        done
    }

    /// Starts a new, empty event (clearing picks, origin, magnitudes and history).
    pub fn new_event(&mut self) {
        self.event = Event::default();
        self.theoretical.clear();
        self.undo.clear();
        self.event_dirty = false;
        self.event_path = None;
        self.selected_catalog = None;
        self.clear_pick_judgement();
    }

    /// Forgets the last auto-pick's association note and locate start.
    pub fn clear_pick_judgement(&mut self) {
        self.autopick_miss = false;
        self.autopick_rejected = None;
        self.locate_start = None;
    }

    /// Stations the UI knows for these channels, one per station.
    fn stations_for(&self, channels: &[Nslc]) -> Vec<Station> {
        let mut ids: Vec<StationId> = channels.iter().map(Nslc::station_id).collect();
        ids.sort();
        ids.dedup();
        ids.into_iter()
            .filter_map(|id| self.stations.get(&id).cloned())
            .collect()
    }

    /// Stations with known coordinates sorted by distance from a point, with the distance
    /// in km.
    pub fn stations_by_distance(&self, lat: f64, lon: f64) -> Vec<(&Station, f64)> {
        let mut v: Vec<(&Station, f64)> = self
            .stations
            .values()
            .filter(|s| s.lat.is_finite() && s.lon.is_finite())
            .map(|s| (s, qn_core::geo::distance_km(lat, lon, s.lat, s.lon)))
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v
    }

    /// The window of the active view at `live_end` (or a default live window).
    pub fn active_window(&self, live_end: Epoch) -> TimeWindow {
        self.workspace
            .active()
            .map(|v| v.resolve(live_end))
            .unwrap_or_else(|| TimeWindow::ending_at(live_end, 120.0))
    }

    /// The right edge of a live view: the clock. A sample stamped after `now`
    /// does not pull the window into the future.
    pub fn live_end(&self, now: Epoch) -> Epoch {
        now
    }

    fn command(&mut self, cmd: Command, now: Epoch) -> Command {
        self.track(&cmd, now);
        cmd
    }

    /// Connect to a real-time source.
    pub fn cmd_connect(&mut self, source: DataSource, streams: Vec<Nslc>, now: Epoch) -> Command {
        self.connections
            .insert(source.name().to_string(), ConnectionStatus::Connecting);
        self.command(Command::Connect { source, streams }, now)
    }

    /// Disconnect from a source.
    pub fn cmd_disconnect(&mut self, source_name: &str, now: Epoch) -> Command {
        self.command(
            Command::Disconnect {
                source_name: source_name.to_string(),
            },
            now,
        )
    }

    /// Fetch station metadata.
    pub fn cmd_fetch_stations(
        &mut self,
        source: DataSource,
        query: StationQuery,
        now: Epoch,
    ) -> Command {
        let id = self.next_id();
        self.command(Command::FetchStations { id, source, query }, now)
    }

    /// Stream (and show) the given channels: subscribes when connected, connects otherwise.
    /// Non-real-time sources fetch the active view's window instead.
    pub fn cmd_stream_selected(
        &mut self,
        source: DataSource,
        nslcs: Vec<Nslc>,
        now: Epoch,
    ) -> Vec<Command> {
        if nslcs.is_empty() {
            return Vec::new();
        }
        self.workspace.open_channels(&nslcs);
        if source.is_realtime() {
            if self.is_connected(source.name()) {
                vec![self.command(
                    Command::Subscribe {
                        source_name: source.name().to_string(),
                        streams: nslcs,
                    },
                    now,
                )]
            } else {
                vec![self.cmd_connect(source, nslcs, now)]
            }
        } else {
            let window = self.active_window(self.live_end(now));
            let id = self.next_id();
            vec![self.command(
                Command::FetchWaveforms {
                    id,
                    source,
                    nslcs,
                    window,
                },
                now,
            )]
        }
    }

    /// Fetch waveforms for the active view's channels and window.
    pub fn cmd_fetch_view(&mut self, source: DataSource, now: Epoch) -> Option<Command> {
        let view = self.workspace.active()?;
        let nslcs = view.channels.clone();
        let window = view.resolve(self.live_end(now));
        if nslcs.is_empty() {
            return None;
        }
        let id = self.next_id();
        Some(self.command(
            Command::FetchWaveforms {
                id,
                source,
                nslcs,
                window,
            },
            now,
        ))
    }

    /// Fetch history for channels being streamed from `provider`; the data joins their live
    /// buffers (see [`Pending::Backfill`]). The window is clamped so it does not extend
    /// past `now`.
    pub fn cmd_backfill(
        &mut self,
        provider: DataSource,
        nslcs: Vec<Nslc>,
        window: TimeWindow,
        now: Epoch,
    ) -> Option<Command> {
        self.cmd_waveform(provider, nslcs, window, now, true)
    }

    /// Fetch a historical window into the archive buffer (it does not join the live
    /// retention). The window is clamped so it does not extend past `now`.
    pub fn cmd_fetch_archive(
        &mut self,
        provider: DataSource,
        nslcs: Vec<Nslc>,
        window: TimeWindow,
        now: Epoch,
    ) -> Option<Command> {
        self.cmd_waveform(provider, nslcs, window, now, false)
    }

    fn cmd_waveform(
        &mut self,
        provider: DataSource,
        nslcs: Vec<Nslc>,
        window: TimeWindow,
        now: Epoch,
        join_live: bool,
    ) -> Option<Command> {
        // Wildcard selectors cannot be fetched one stream at a time.
        let nslcs: Vec<Nslc> = nslcs
            .into_iter()
            .filter(|n| {
                ![&n.net, &n.sta, &n.loc, &n.cha]
                    .iter()
                    .any(|c| c.contains(['*', '?']))
            })
            .collect();
        let window = TimeWindow::new(window.start, window.end.min(now));
        if nslcs.is_empty() || window.duration() <= 0.0 {
            return None;
        }
        let id = self.next_id();
        let cmd = self.command(
            Command::FetchWaveforms {
                id,
                source: provider,
                nslcs,
                window,
            },
            now,
        );
        // A gap fill is drawn on the trace (hatch / 「無資料」). It must not
        // light the status-bar spinner, or a quiet view never settles.
        self.progress.remove(&id);
        if join_live {
            self.pending.insert(id, Pending::Backfill);
        }
        Some(cmd)
    }

    /// Fetch an event catalog.
    pub fn cmd_fetch_catalog(
        &mut self,
        source: DataSource,
        query: EventQuery,
        now: Epoch,
    ) -> Command {
        let id = self.next_id();
        self.command(Command::FetchCatalog { id, source, query }, now)
    }

    /// Make a catalog event the current event: a new view with the `nearest` closest stations'
    /// channels over `[origin − pre, origin + post]`, waveform fetch, and theoretical arrivals.
    #[allow(clippy::too_many_arguments)]
    pub fn cmd_load_catalog_event(
        &mut self,
        entry: &CatalogEntry,
        source: DataSource,
        model: VelocityModelChoice,
        nearest: usize,
        pre_s: f64,
        post_s: f64,
        now: Epoch,
    ) -> Vec<Command> {
        self.new_event();
        self.selected_catalog = Some(entry.id.clone());
        let origin = Origin {
            hypo: Hypocenter {
                time: entry.time,
                lat: entry.lat,
                lon: entry.lon,
                depth_km: entry.depth_km,
            },
            method: "catalog".into(),
            velocity_model: entry.provider.clone(),
            quality: ' ',
            quality_fit: ' ',
            quality_geometry: ' ',
            ..Default::default()
        };
        self.event.id = entry.id.clone();
        self.event.origin = Some(origin.clone());
        let near: Vec<(StationId, Vec<Nslc>)> = self
            .stations_by_distance(entry.lat, entry.lon)
            .into_iter()
            .filter(|(s, _)| !s.channels.is_empty())
            .take(nearest)
            .map(|(s, _)| (s.id.clone(), s.nslcs()))
            .collect();
        let channels: Vec<Nslc> = near.iter().flat_map(|(_, c)| c.clone()).collect();
        let stations: Vec<StationId> = near.into_iter().map(|(id, _)| id).collect();
        let window = TimeWindow::new(entry.time - pre_s, entry.time + post_s).not_after(now);
        let title = format!(
            "{} M{}",
            qn_core::time::format(entry.time, "%m-%d %H:%M"),
            mag_label(entry)
        );
        self.workspace
            .new_view(title, channels.clone(), ViewWindow::Fixed(window));
        self.workspace.selected = channels.first().cloned();
        let mut cmds = Vec::new();
        if !channels.is_empty() {
            let id = self.next_id();
            cmds.push(self.command(
                Command::FetchWaveforms {
                    id,
                    source,
                    nslcs: channels,
                    window,
                },
                now,
            ));
        }
        if !stations.is_empty() {
            let id = self.next_id();
            cmds.push(self.command(
                Command::TheoreticalArrivals {
                    id,
                    origin,
                    stations,
                    model,
                },
                now,
            ));
        }
        cmds
    }

    /// Every component held for these stations over `[t0, t1]` (three-component picking
    /// wants the horizontals even when a view shows only the verticals).
    pub fn station_traces(&self, stations: &[StationId], t0: Epoch, t1: Epoch) -> Vec<Trace> {
        self.streams
            .channels()
            .iter()
            .filter(|n| stations.contains(&n.station_id()))
            .flat_map(|n| self.streams.extract(n, t0, t1))
            .collect()
    }

    /// Every channel's data over `[t0, t1]`.
    pub fn all_traces(&self, t0: Epoch, t1: Epoch) -> Vec<Trace> {
        self.streams
            .channels()
            .iter()
            .flat_map(|n| self.streams.extract(n, t0, t1))
            .collect()
    }

    /// The stations of the active view, its window and their data.
    fn view_data(&self, now: Epoch) -> Option<(Vec<Nslc>, TimeWindow, Vec<Trace>)> {
        let view = self.workspace.active()?;
        if view.channels.is_empty() {
            return None;
        }
        let window = view.resolve(self.live_end(now));
        let mut stations: Vec<StationId> = view.channels.iter().map(Nslc::station_id).collect();
        stations.sort();
        stations.dedup();
        let traces = self.station_traces(&stations, window.start, window.end);
        Some((view.channels.clone(), window, traces))
    }

    /// Automatic picking on the active view's stations and window.
    pub fn cmd_autopick(
        &mut self,
        method: PickMethod,
        params: PickParams,
        now: Epoch,
    ) -> Option<Command> {
        let (channels, window, traces) = self.view_data(now)?;
        let stations = self.stations_for(&channels);
        let id = self.next_id();
        Some(self.command(
            Command::AutoPick {
                id,
                method,
                params,
                channels,
                window,
                traces,
                stations,
            },
            now,
        ))
    }

    /// The whole automatic pipeline on the active view's stations and window.
    pub fn cmd_auto_locate(
        &mut self,
        method: PickMethod,
        params: PickParams,
        options: LocateOptions,
        now: Epoch,
    ) -> Option<Command> {
        let (_, window, traces) = self.view_data(now)?;
        self.model = options.model.clone();
        let id = self.next_id();
        Some(self.command(
            Command::AutoLocate {
                id,
                method,
                params,
                options,
                window,
                traces,
            },
            now,
        ))
    }

    /// The time span around the current event that magnitudes and exports want: the
    /// origin (or first pick) − 60 s to the last pick (or origin) + 240 s.
    pub fn event_span(&self) -> Option<(Epoch, Epoch)> {
        let times = self.event.picks.iter().map(|p| p.time);
        let origin = self.event.origin.as_ref().map(|o| o.hypo.time);
        let first = times.clone().chain(origin).fold(f64::INFINITY, f64::min);
        let last = times.chain(origin).fold(f64::NEG_INFINITY, f64::max);
        (first.is_finite() && last.is_finite()).then_some((first - 60.0, last + 240.0))
    }

    /// Locate the current event. With `options.rescan`, the command carries the data and
    /// picker (`method`, `params`) to recompute the automatic picks the rescan needs when
    /// the backend no longer has them (after a restart, or for another event).
    pub fn cmd_locate(
        &mut self,
        options: LocateOptions,
        method: PickMethod,
        params: PickParams,
        now: Epoch,
    ) -> Command {
        let id = self.next_id();
        let event = self.event.clone();
        self.model = options.model.clone();
        let rescan = if options.rescan {
            self.rescan_input(method, params)
        } else {
            None
        };
        let start = self.locate_start;
        self.command(
            Command::Locate {
                id,
                event,
                options,
                rescan,
                start,
            },
            now,
        )
    }

    /// The data a rescan of the current event works on: every station's data from 30 s
    /// before the first pick (or origin) to 90 s after the last one.
    pub fn rescan_input(&self, method: PickMethod, params: PickParams) -> Option<RescanInput> {
        let times = self.event.picks.iter().map(|p| p.time);
        let origin = self.event.origin.as_ref().map(|o| o.hypo.time);
        let first = times.clone().chain(origin).fold(f64::INFINITY, f64::min);
        let last = times.chain(origin).fold(f64::NEG_INFINITY, f64::max);
        if !(first.is_finite() && last.is_finite()) {
            return None;
        }
        let window = TimeWindow::new(first - 30.0, last + 90.0);
        let traces = self.all_traces(window.start, window.end);
        (!traces.is_empty()).then_some(RescanInput {
            method,
            params,
            window,
            traces,
        })
    }

    /// Compute magnitudes of the current event (with every channel's data around it), with
    /// the velocity model it was located with.
    pub fn cmd_magnitudes(&mut self, kinds: Vec<MagType>, now: Epoch) -> Command {
        let id = self.next_id();
        let event = self.event.clone();
        let traces = self
            .event_span()
            .map(|(a, b)| self.all_traces(a, b))
            .unwrap_or_default();
        let model = self.model.clone();
        self.command(
            Command::ComputeMagnitudes {
                id,
                event,
                kinds,
                traces,
                model,
            },
            now,
        )
    }

    /// The stations the 3-D tables are built for on request: those of every wave view and
    /// of the event's picks, sorted and unique.
    pub fn table_stations(&self) -> Vec<StationId> {
        let mut ids: Vec<StationId> = self
            .workspace
            .views
            .iter()
            .flat_map(|v| v.channels.iter().map(Nslc::station_id))
            .chain(self.event.picks.iter().map(|p| p.nslc.station_id()))
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Build the 3-D travel-time tables of [`Self::table_stations`] now; `None` without
    /// stations.
    pub fn cmd_build_tables(&mut self, now: Epoch) -> Option<Command> {
        let stations = self.table_stations();
        if stations.is_empty() {
            return None;
        }
        let id = self.next_id();
        Some(self.command(Command::BuildTables { id, stations }, now))
    }

    /// Theoretical arrivals of the current origin at every known station.
    pub fn cmd_theoretical(&mut self, model: VelocityModelChoice, now: Epoch) -> Option<Command> {
        let origin = self.event.origin.clone()?;
        let stations: Vec<StationId> = self.stations.keys().cloned().collect();
        if stations.is_empty() {
            return None;
        }
        let id = self.next_id();
        Some(self.command(
            Command::TheoreticalArrivals {
                id,
                origin,
                stations,
                model,
            },
            now,
        ))
    }

    /// Spectrogram of a channel.
    pub fn cmd_spectrogram(
        &mut self,
        nslc: Nslc,
        window: TimeWindow,
        params: SpectrogramParams,
        now: Epoch,
    ) -> Command {
        let id = self.next_id();
        let traces = self.streams.extract(&nslc, window.start, window.end);
        self.command(
            Command::ComputeSpectrogram {
                id,
                nslc,
                window,
                params,
                traces,
            },
            now,
        )
    }

    /// Remembers that `view` is waiting on spectrogram request `id`, replacing any older one.
    pub fn note_spectrogram_request(
        &mut self,
        view: ViewId,
        id: RequestId,
        nslc: Nslc,
        window: TimeWindow,
        now: Epoch,
    ) {
        self.spectrogram_pending.insert(
            (view, nslc.clone()),
            SpectrogramPending {
                id,
                nslc,
                window,
                sent_at: now,
            },
        );
    }

    /// Drops the in-flight spectrogram request with this id, if it is still that channel's current one.
    fn take_spectrogram_pending(
        &mut self,
        id: RequestId,
    ) -> Option<((ViewId, Nslc), SpectrogramPending)> {
        let key = self
            .spectrogram_pending
            .iter()
            .find(|(_, pending)| pending.id == id)
            .map(|(key, _)| key.clone())?;
        self.spectrogram_pending
            .remove(&key)
            .map(|pending| (key, pending))
    }

    /// Display filter for the active view (clears filtered data when the filter is off).
    pub fn cmd_filter_active_view(&mut self, now: Epoch) -> Option<Command> {
        let view = self.workspace.active()?;
        let filter = view.filter;
        let nslcs = view.channels.clone();
        let window = view.resolve(self.live_end(now));
        if !filter.is_active() {
            for n in &nslcs {
                self.filtered.remove(n);
            }
            return None;
        }
        if nslcs.is_empty() {
            return None;
        }
        let live = view.is_live();
        let traces = nslcs
            .iter()
            .flat_map(|n| self.streams.extract(n, window.start, window.end))
            .collect();
        let id = self.next_id();
        Some(self.command(
            Command::SetDisplayFilter {
                id,
                nslcs,
                window,
                filter,
                live,
                traces,
            },
            now,
        ))
    }

    /// Save the event as JSON.
    pub fn cmd_save(&mut self, path: PathBuf, now: Epoch) -> Command {
        let id = self.next_id();
        let event = self.event.clone();
        self.command(Command::SaveEvent { id, path, event }, now)
    }

    /// Load an event from JSON.
    pub fn cmd_load(&mut self, path: PathBuf, now: Epoch) -> Command {
        let id = self.next_id();
        self.command(Command::LoadEvent { id, path }, now)
    }

    /// Export the event (miniSEED carries the data of the picked stations).
    pub fn cmd_export(&mut self, path: PathBuf, format: ExportFormat, now: Epoch) -> Command {
        let id = self.next_id();
        let event = self.event.clone();
        let traces = match (format, self.event_span()) {
            (ExportFormat::MiniSeed, Some((a, b))) => self.all_traces(a, b),
            _ => Vec::new(),
        };
        self.command(
            Command::Export {
                id,
                path,
                format,
                event,
                traces,
            },
            now,
        )
    }
}

/// Combines station metadata from several sources: a listing without coordinates (SeedLink
/// `INFO STREAMS`) keeps the coordinates and name already known, and channels are united
/// (the newer description of a channel wins, keeping response data it lacks).
pub fn merge_station(existing: Option<&Station>, incoming: Station) -> Station {
    let Some(old) = existing else {
        return incoming;
    };
    let mut s = incoming;
    if !(s.lat.is_finite() && s.lon.is_finite()) && old.lat.is_finite() && old.lon.is_finite() {
        s.lat = old.lat;
        s.lon = old.lon;
        s.elev_m = old.elev_m;
    }
    if s.name.trim().is_empty() {
        s.name = old.name.clone();
    }
    for c in &old.channels {
        match s
            .channels
            .iter_mut()
            .find(|x| x.loc == c.loc && x.cha == c.cha)
        {
            Some(x) => {
                if (x.rate.is_nan() || x.rate <= 0.0) && c.rate > 0.0 {
                    x.rate = c.rate;
                }
                if x.sensitivity.is_none() {
                    x.sensitivity = c.sensitivity;
                    x.sensitivity_freq = c.sensitivity_freq;
                }
                if x.paz.is_none() {
                    x.paz = c.paz.clone();
                }
            }
            None => s.channels.push(c.clone()),
        }
    }
    s
}

fn mag_label(e: &CatalogEntry) -> String {
    e.magnitude
        .map(|m| format!("{m:.1}"))
        .unwrap_or_else(|| "?".into())
}

/// Options for [`apply_with`].
#[derive(Clone, Copy, Debug, Default)]
pub struct FoldOptions {
    /// The inspector (or the event pane) is already showing picks, the origin and
    /// magnitudes, so those toasts are skipped.
    pub suppress_result_toasts: bool,
}

/// Folds one backend message into the state; returns follow-up commands.
pub fn apply(state: &mut AppState, msg: Message, now: Epoch) -> Vec<Command> {
    apply_with(
        state,
        msg,
        now,
        FoldOptions {
            suppress_result_toasts: false,
        },
    )
}

/// [`apply`] with [`FoldOptions`].
pub fn apply_with(
    state: &mut AppState,
    msg: Message,
    now: Epoch,
    opts: FoldOptions,
) -> Vec<Command> {
    let mut follow = Vec::new();
    match msg {
        Message::Connection {
            source_name,
            status,
        } => {
            let previous = state
                .connections
                .insert(source_name.clone(), status.clone());
            if previous.as_ref() != Some(&status) {
                match &status {
                    ConnectionStatus::Connected => state.notify.toast(
                        LogLevel::Info,
                        tr_args("toast.connected", &[("source", &source_name)]),
                        now,
                    ),
                    ConnectionStatus::Disconnected => state.notify.toast(
                        LogLevel::Info,
                        tr_args("toast.disconnected", &[("source", &source_name)]),
                        now,
                    ),
                    ConnectionStatus::Error(e) => state.notify.toast(
                        LogLevel::Error,
                        tr_args(
                            "toast.connection_error",
                            &[("source", &source_name), ("error", e)],
                        ),
                        now,
                    ),
                    ConnectionStatus::Connecting => {}
                }
            }
        }
        Message::Stations {
            id: _,
            source_name,
            stations,
        } => {
            let n = stations.len();
            for s in stations {
                state
                    .station_sources
                    .insert(s.id.clone(), source_name.clone());
                let merged = merge_station(state.stations.get(&s.id), s);
                state.stations.insert(merged.id.clone(), merged);
            }
            state.notify.log(
                LogLevel::Info,
                tr_args("toast.stations", &[("n", &n), ("source", &source_name)]),
                now,
            );
        }
        Message::Traces { id, live, traces } => {
            let backfill = id.is_some_and(|id| state.pending.get(&id) == Some(&Pending::Backfill));
            for t in traces {
                if backfill {
                    state.streams.insert_backfill(t);
                } else {
                    state.streams.insert(t, live, now);
                }
            }
        }
        Message::FilteredTraces {
            id: _,
            filter,
            traces,
        } => {
            let mut by_channel: HashMap<Nslc, Vec<Trace>> = HashMap::new();
            for t in traces {
                by_channel.entry(t.nslc.clone()).or_default().push(t);
            }
            let retention = state.streams.retention_s();
            for (nslc, traces) in by_channel {
                let mut buffer = TraceBuffer::new(Some(retention));
                for t in traces {
                    buffer.insert(t);
                }
                state.filtered.insert(nslc, FilteredData { filter, buffer });
            }
        }
        Message::FilteredLive { filter, traces } => {
            for t in traces {
                if let Some(f) = state.filtered.get_mut(&t.nslc)
                    && f.filter == filter
                {
                    f.buffer.insert(t);
                }
            }
        }
        Message::StreamStats { source_name, stats } => {
            state.link_stats.insert(source_name, stats);
        }
        Message::TableProgress(t) => state.tables = t,
        Message::AutoEvents { id: _, events } => {
            let n = events.len();
            // The best event: the one with the most phases used.
            let best = events
                .iter()
                .enumerate()
                .max_by_key(|(_, e)| e.origin.as_ref().map_or(0, |o| o.n_p + o.n_s))
                .map(|(i, _)| i);
            match best {
                Some(i) => {
                    let mut events = events;
                    let e = events.remove(i);
                    let before = state.event.picks.clone();
                    state.event = e;
                    state.undo.record(before);
                    state.event_dirty = true;
                    state.clear_pick_judgement();
                    state.other_events = events;
                    state.notify.toast(
                        LogLevel::Info,
                        tr_args("toast.auto_events", &[("n", &n)]),
                        now,
                    );
                    if let Some(cmd) = state.cmd_theoretical(state.model.clone(), now) {
                        follow.push(cmd);
                    }
                }
                None => state
                    .notify
                    .toast(LogLevel::Warn, tr("toast.no_auto_events"), now),
            }
        }
        Message::Picks {
            id: _,
            picks,
            association,
        } => {
            // An auto-pick that associated nothing keeps no picks and says so in the
            // inspector. A rescan (`association` is `None`) only replaces automatic picks.
            let (picks, announce) = match association {
                Some(a) => {
                    let found = a.start.is_some();
                    state.autopick_rejected = Some(a.rejected);
                    state.locate_start = a.start;
                    state.autopick_miss = !found;
                    (if found { picks } else { Vec::new() }, found)
                }
                None => (picks, true),
            };
            let n = picks.len();
            state.edit(PickEdit::ReplaceAuto(picks));
            if announce && !opts.suppress_result_toasts {
                state.notify.toast(
                    LogLevel::Info,
                    tr_args("toast.autopicks", &[("n", &n)]),
                    now,
                );
            }
        }
        Message::Origin { id: _, origin } => {
            let text = tr_args(
                "toast.located",
                &[
                    ("lat", &format!("{:.3}", origin.hypo.lat)),
                    ("lon", &format!("{:.3}", origin.hypo.lon)),
                    ("depth", &format!("{:.1}", origin.hypo.depth_km)),
                    ("quality", &origin.quality),
                ],
            );
            state.event.origin = Some(origin);
            state.event_dirty = true;
            if !opts.suppress_result_toasts {
                state.notify.toast(LogLevel::Info, text, now);
            }
            if let Some(cmd) = state.cmd_theoretical(state.model.clone(), now) {
                follow.push(cmd);
            }
        }
        Message::Magnitudes { id: _, magnitudes } => {
            // One toast per batch ("ML 5.3 (4 stations) · Mw 5.7 (4 stations)"),
            // not one per magnitude type.
            let mut parts = Vec::with_capacity(magnitudes.len());
            for m in magnitudes {
                state
                    .event
                    .magnitudes
                    .retain(|old| old.mag_type != m.mag_type);
                parts.push(tr_args(
                    "toast.magnitude",
                    &[
                        ("type", &m.mag_type),
                        ("value", &format!("{:.1}", m.value)),
                        ("n", &m.n_used()),
                    ],
                ));
                state.event.magnitudes.push(m);
            }
            if !parts.is_empty() && !opts.suppress_result_toasts {
                state.notify.toast(LogLevel::Info, parts.join(" · "), now);
            }
            state.event_dirty = true;
        }
        Message::TheoreticalArrivals { id: _, arrivals } => state.theoretical = arrivals,
        Message::Spectrogram { id, grid } => {
            if let Some((key, pending)) = state.take_spectrogram_pending(id) {
                let window_len = pending.window.duration();
                state.view_spectrograms.insert(
                    key,
                    ViewSpectrogram {
                        t0: pending.window.start,
                        t1: pending.window.end,
                        window_len,
                        grid: grid.clone(),
                    },
                );
            }
            state.spectrograms.insert(grid.nslc.clone(), grid);
        }
        Message::Catalog { id: _, entries } => {
            let n = entries.len();
            state.catalog = entries;
            state
                .notify
                .toast(LogLevel::Info, tr_args("toast.catalog", &[("n", &n)]), now);
        }
        Message::EventLoaded { id: _, path, event } => {
            state.new_event();
            state.event = event;
            state.event_path = Some(path.clone());
            state.notify.toast(
                LogLevel::Info,
                tr_args("toast.loaded", &[("path", &path.display())]),
                now,
            );
        }
        Message::Saved { id, path } => {
            if let Some(Pending::SaveEvent(_)) = state.pending.get(&id) {
                state.event_dirty = false;
                state.event_path = Some(path.clone());
            }
            state.notify.toast(
                LogLevel::Info,
                tr_args("toast.saved", &[("path", &path.display())]),
                now,
            );
        }
        Message::Progress {
            id,
            label,
            fraction,
        } => {
            let started = state.progress.get(&id).map(|p| p.started).unwrap_or(now);
            state.progress.insert(
                id,
                ProgressEntry {
                    label,
                    fraction,
                    started,
                },
            );
        }
        Message::Done { id } => {
            state.progress.remove(&id);
            // A spectrogram that found no data yet ends here, with no grid.
            state.take_spectrogram_pending(id);
            if state.pending.remove(&id) == Some(Pending::Tables) && state.tables.requested > 0 {
                let t = state.tables;
                state.notify.toast(
                    if t.failed > 0 {
                        LogLevel::Warn
                    } else {
                        LogLevel::Info
                    },
                    tr_args(
                        "toast.tables_ready",
                        &[("ready", &t.ready), ("total", &t.requested)],
                    ),
                    now,
                );
            }
        }
        Message::Log { level, text } => state.notify.log(level, text, now),
        Message::Error { id, text } => {
            if let Some(id) = id {
                state.progress.remove(&id);
                state.take_spectrogram_pending(id);
                // A failed backfill has to leave `pending`, or the helicorder never retries it.
                if matches!(state.pending.get(&id), Some(Pending::Backfill)) {
                    state.pending.remove(&id);
                }
            }
            state.notify.toast(
                LogLevel::Error,
                format!("{}: {text}", tr("toast.error")),
                now,
            );
        }
    }
    follow
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_core::{Magnitude, Phase, Pick, PickSource};

    fn z(sta: &str) -> Nslc {
        Nslc::new("TW", sta, "", "HHZ")
    }

    fn with_fixture_stations() -> AppState {
        let mut s = AppState::default();
        apply(
            &mut s,
            Message::Stations {
                id: None,
                source_name: crate::backend::TAIWAN_SOURCE_NAME.into(),
                stations: crate::backend::fixture_bh_stations(),
            },
            0.0,
        );
        s
    }

    #[test]
    fn connection_changes_toast_once() {
        let mut s = AppState::default();
        let m = Message::Connection {
            source_name: "Demo".into(),
            status: ConnectionStatus::Connected,
        };
        apply(&mut s, m.clone(), 0.0);
        apply(&mut s, m, 1.0);
        assert!(s.is_connected("Demo"));
        assert_eq!(s.notify.toasts().len(), 1);
        apply(
            &mut s,
            Message::Connection {
                source_name: "Demo".into(),
                status: ConnectionStatus::Error("boom".into()),
            },
            2.0,
        );
        assert!(!s.is_connected("Demo"));
        assert_eq!(s.notify.toasts().last().unwrap().level, LogLevel::Error);
    }

    #[test]
    fn traces_go_to_live_or_archive() {
        let mut s = AppState::default();
        let t = Trace::new(z("HWA"), 100.0, 100.0, vec![0.0; 50]);
        apply(
            &mut s,
            Message::Traces {
                id: None,
                live: true,
                traces: vec![t.clone()],
            },
            101.0,
        );
        apply(
            &mut s,
            Message::Traces {
                id: Some(3),
                live: false,
                traces: vec![t],
            },
            101.0,
        );
        assert!(s.streams.live(&z("HWA")).is_some());
        assert!(s.streams.archive(&z("HWA")).is_some());
        assert!(s.streams.is_streaming(101.0));
    }

    #[test]
    fn auto_picks_are_one_undoable_edit() {
        let mut s = AppState::default();
        s.edit(PickEdit::Upsert(Pick::manual(z("HWA"), Phase::P, 10.0)));
        let mut a = Pick::manual(z("TTN"), Phase::P, 12.0);
        a.source = PickSource::StaLta;
        let mut b = Pick::manual(z("HWA"), Phase::P, 10.3);
        b.source = PickSource::StaLta;
        apply(
            &mut s,
            Message::Picks {
                id: 1,
                picks: vec![a, b],
                association: None,
            },
            0.0,
        );
        assert_eq!(s.event.picks.len(), 2); // manual HWA P kept, TTN added
        assert!(s.event_dirty);
        assert!(s.undo());
        assert_eq!(s.event.picks.len(), 1);
        assert!(s.redo());
        assert_eq!(s.event.picks.len(), 2);
        assert!(!s.edit(PickEdit::Remove {
            sta: StationId::new("TW", "NONE"),
            phase: Phase::S
        }));
    }

    #[test]
    fn an_unassociated_auto_pick_keeps_no_picks_and_no_toast() {
        let mut s = AppState::default();
        s.edit(PickEdit::Upsert(Pick::manual(z("HWA"), Phase::P, 10.0)));
        let mut noise = Pick::manual(z("TTN"), Phase::P, 80.0);
        noise.source = PickSource::StaLta;
        apply(
            &mut s,
            Message::Picks {
                id: 1,
                picks: vec![noise],
                association: Some(crate::backend::PickAssociation {
                    rejected: 4,
                    events: 0,
                    start: None,
                }),
            },
            0.0,
        );
        assert_eq!(s.event.picks.len(), 1, "the manual pick stays");
        assert_eq!(s.event.picks[0].source, PickSource::Manual);
        assert!(s.autopick_miss);
        assert_eq!(s.autopick_rejected, Some(4));
        assert!(s.locate_start.is_none());
        assert!(
            s.notify.toasts().is_empty(),
            "the inspector carries the message"
        );
        assert_eq!(
            crate::i18n::tr_in(crate::i18n::Lang::ZhTw, "event.none_found"),
            "此時段未偵測到地震"
        );
        s.clear_pick_judgement();
        assert!(!s.autopick_miss && s.autopick_rejected.is_none());
    }

    #[test]
    fn an_associated_auto_pick_stores_the_locate_start() {
        let mut s = AppState::default();
        let mut p = Pick::manual(z("HWA"), Phase::P, 12.0);
        p.source = PickSource::StaLta;
        let start = Hypocenter {
            time: 10.0,
            lat: 23.5,
            lon: 121.2,
            depth_km: 8.0,
        };
        apply(
            &mut s,
            Message::Picks {
                id: 1,
                picks: vec![p],
                association: Some(crate::backend::PickAssociation {
                    rejected: 2,
                    events: 1,
                    start: Some(start),
                }),
            },
            0.0,
        );
        assert_eq!(s.event.picks.len(), 1);
        assert!(!s.autopick_miss);
        assert_eq!(s.autopick_rejected, Some(2));
        assert_eq!(s.locate_start, Some(start));
        assert_eq!(s.notify.toasts().len(), 1);
        let cmd = s.cmd_locate(
            LocateOptions::default(),
            PickMethod::StaLta,
            PickParams::default(),
            20.0,
        );
        match cmd {
            Command::Locate {
                start: got, event, ..
            } => {
                assert_eq!(got, Some(start));
                assert_eq!(event.picks.len(), 1);
            }
            c => panic!("unexpected {c:?}"),
        }
    }

    #[test]
    fn origin_triggers_theoretical_arrivals() {
        let mut s = with_fixture_stations();
        let origin = Origin {
            hypo: Hypocenter {
                time: 0.0,
                lat: 23.5,
                lon: 121.0,
                depth_km: 10.0,
            },
            ..Default::default()
        };
        let follow = apply(
            &mut s,
            Message::Origin {
                id: 9,
                origin: origin.clone(),
            },
            0.0,
        );
        assert_eq!(s.event.origin, Some(origin));
        assert_eq!(follow.len(), 1);
        match &follow[0] {
            Command::TheoreticalArrivals { stations, .. } => {
                assert_eq!(stations.len(), s.stations.len());
                assert!(stations.len() >= 5);
            }
            c => panic!("unexpected {c:?}"),
        }
        assert!(s.busy());
        let id = follow[0].id().unwrap();
        apply(&mut s, Message::Done { id }, 1.0);
        assert!(!s.busy());
    }

    #[test]
    fn magnitudes_replace_same_type() {
        let mut s = AppState::default();
        let m = |v| Magnitude {
            mag_type: MagType::ML,
            value: v,
            uncertainty: 0.1,
            station_magnitudes: vec![],
        };
        apply(
            &mut s,
            Message::Magnitudes {
                id: 1,
                magnitudes: vec![m(3.0)],
            },
            0.0,
        );
        apply(
            &mut s,
            Message::Magnitudes {
                id: 2,
                magnitudes: vec![m(3.4)],
            },
            0.0,
        );
        assert_eq!(s.event.magnitudes.len(), 1);
        assert_eq!(s.event.magnitudes[0].value, 3.4);
    }

    #[test]
    fn result_toasts_are_skipped_when_the_inspector_shows_them() {
        let mut s = AppState::default();
        let pick =
            qn_core::Pick::manual(qn_core::Nslc::new("TW", "HWA", "", "HHZ"), Phase::P, 10.0);
        let opts = FoldOptions {
            suppress_result_toasts: true,
        };
        apply_with(
            &mut s,
            Message::Picks {
                id: 1,
                picks: vec![pick],
                association: None,
            },
            0.0,
            opts,
        );
        apply_with(
            &mut s,
            Message::Magnitudes {
                id: 2,
                magnitudes: vec![Magnitude {
                    mag_type: MagType::ML,
                    value: 3.0,
                    uncertainty: 0.1,
                    station_magnitudes: vec![],
                }],
            },
            0.0,
            opts,
        );
        assert!(s.notify.toasts().is_empty());
        assert_eq!(s.event.picks.len(), 1);
        assert_eq!(s.event.magnitudes.len(), 1);
        apply(
            &mut s,
            Message::Magnitudes {
                id: 3,
                magnitudes: vec![Magnitude {
                    mag_type: MagType::Mw,
                    value: 3.2,
                    uncertainty: 0.1,
                    station_magnitudes: vec![],
                }],
            },
            1.0,
        );
        assert_eq!(s.notify.toasts().len(), 1);
    }

    #[test]
    fn a_batch_of_magnitudes_raises_one_toast() {
        let mut s = AppState::default();
        let m = |t, v| Magnitude {
            mag_type: t,
            value: v,
            uncertainty: 0.1,
            station_magnitudes: vec![],
        };
        let before = s.notify.toasts().len();
        apply(
            &mut s,
            Message::Magnitudes {
                id: 1,
                magnitudes: vec![
                    m(MagType::ML, 5.3),
                    m(MagType::Mw, 5.7),
                    m(MagType::Mpd, 5.3),
                ],
            },
            0.0,
        );
        assert_eq!(s.notify.toasts().len(), before + 1);
        let text = &s.notify.toasts().last().unwrap().text;
        for t in ["ML 5.3", "Mw 5.7", "Mpd 5.3"] {
            assert!(text.contains(t), "{text:?} lacks {t}");
        }
        assert_eq!(s.event.magnitudes.len(), 3);
        // An empty batch says nothing.
        apply(
            &mut s,
            Message::Magnitudes {
                id: 2,
                magnitudes: vec![],
            },
            0.0,
        );
        assert_eq!(s.notify.toasts().len(), before + 1);
    }

    #[test]
    fn progress_done_and_errors() {
        let mut s = AppState::default();
        let cmd = s.cmd_locate(
            LocateOptions::default(),
            PickMethod::StaLta,
            PickParams::default(),
            5.0,
        );
        let id = cmd.id().unwrap();
        assert_eq!(s.progress[&id].label, "cmd.locate");
        apply(
            &mut s,
            Message::Progress {
                id,
                label: "iterating".into(),
                fraction: Some(0.5),
            },
            6.0,
        );
        assert_eq!(s.progress[&id].fraction, Some(0.5));
        assert_eq!(s.progress[&id].started, 5.0);
        apply(
            &mut s,
            Message::Error {
                id: Some(id),
                text: "too few picks".into(),
            },
            7.0,
        );
        assert!(s.progress.is_empty());
        assert!(
            s.notify
                .toasts()
                .iter()
                .any(|t| t.level == LogLevel::Error && t.text.contains("too few picks"))
        );
    }

    #[test]
    fn save_clears_dirty_only_for_saves() {
        let mut s = AppState::default();
        s.edit(PickEdit::Upsert(Pick::manual(z("HWA"), Phase::P, 10.0)));
        let exp = s.cmd_export(PathBuf::from("a.h71"), ExportFormat::Hypo71Phase, 0.0);
        apply(
            &mut s,
            Message::Saved {
                id: exp.id().unwrap(),
                path: "a.h71".into(),
            },
            0.0,
        );
        assert!(s.event_dirty);
        let save = s.cmd_save(PathBuf::from("a.json"), 0.0);
        apply(
            &mut s,
            Message::Saved {
                id: save.id().unwrap(),
                path: "a.json".into(),
            },
            0.0,
        );
        assert!(!s.event_dirty);
        assert_eq!(s.event_path, Some(PathBuf::from("a.json")));
    }

    #[test]
    fn loading_an_event_resets_history() {
        let mut s = AppState::default();
        s.edit(PickEdit::Upsert(Pick::manual(z("HWA"), Phase::P, 10.0)));
        let ev = Event {
            id: "x".into(),
            ..Default::default()
        };
        apply(
            &mut s,
            Message::EventLoaded {
                id: 1,
                path: "x.json".into(),
                event: ev.clone(),
            },
            0.0,
        );
        assert_eq!(s.event, ev);
        assert!(!s.undo.can_undo());
        assert!(!s.event_dirty);
    }

    #[test]
    fn catalog_event_opens_nearest_stations() {
        let mut s = with_fixture_stations();
        let entry = CatalogEntry {
            id: "ev1".into(),
            time: 1000.0,
            lat: 23.97,
            lon: 121.6,
            depth_km: 15.0,
            magnitude: Some(4.2),
            mag_type: Some("ML".into()),
            region: "Hualien".into(),
            provider: "Demo".into(),
        };
        let cmds = s.cmd_load_catalog_event(
            &entry,
            DataSource::Fdsn(crate::backend::default_fdsn_providers()[0].clone()),
            VelocityModelChoice::default(),
            3,
            30.0,
            120.0,
            5_000.0,
        );
        assert_eq!(cmds.len(), 2);
        match &cmds[0] {
            Command::FetchWaveforms { nslcs, window, .. } => {
                assert_eq!(nslcs.len(), 9);
                assert!(nslcs.iter().any(|n| n.sta == "NACB")); // the closest station
                assert_eq!(*window, TimeWindow::new(970.0, 1120.0));
            }
            c => panic!("unexpected {c:?}"),
        }
        let view = s.workspace.active().unwrap();
        assert_eq!(view.channels.len(), 9);
        assert_eq!(
            view.window,
            ViewWindow::Fixed(TimeWindow::new(970.0, 1120.0))
        );
        assert!(view.title.contains("M4.2"));
        assert_eq!(s.event.origin.as_ref().unwrap().hypo.depth_km, 15.0);
        assert_eq!(s.selected_catalog.as_deref(), Some("ev1"));
    }

    #[test]
    fn stream_selected_connects_then_subscribes() {
        let mut s = AppState::default();
        let src = DataSource::SeedLink(crate::backend::taiwan_seedlink());
        let cmds = s.cmd_stream_selected(src.clone(), vec![z("HWA")], 0.0);
        assert!(matches!(cmds[0], Command::Connect { .. }));
        assert_eq!(s.workspace.active().unwrap().channels, vec![z("HWA")]);
        apply(
            &mut s,
            Message::Connection {
                source_name: crate::backend::TAIWAN_SOURCE_NAME.into(),
                status: ConnectionStatus::Connected,
            },
            0.0,
        );
        let cmds = s.cmd_stream_selected(src.clone(), vec![z("TTN")], 0.0);
        assert!(matches!(cmds[0], Command::Subscribe { .. }));
        let fdsn = DataSource::Fdsn(crate::backend::default_fdsn_providers()[0].clone());
        let cmds = s.cmd_stream_selected(fdsn, vec![z("NCU")], 100.0);
        assert!(matches!(cmds[0], Command::FetchWaveforms { .. }));
        assert!(s.cmd_stream_selected(src, vec![], 0.0).is_empty());
    }

    #[test]
    fn filter_command_and_results() {
        let mut s = AppState::default();
        s.workspace.open_channels(&[z("HWA")]);
        assert!(s.cmd_filter_active_view(0.0).is_none()); // filter off
        s.workspace.active_mut().filter.kind = crate::backend::FilterKind::Bandpass;
        let cmd = s.cmd_filter_active_view(100.0).unwrap();
        assert!(matches!(cmd, Command::SetDisplayFilter { .. }));
        let f = s.workspace.active().unwrap().filter;
        let t = Trace::new(z("HWA"), 0.0, 100.0, vec![0.0; 10]);
        apply(
            &mut s,
            Message::FilteredTraces {
                id: 1,
                filter: f,
                traces: vec![t],
            },
            0.0,
        );
        assert!(s.filtered.contains_key(&z("HWA")));
        s.workspace.active_mut().filter.kind = crate::backend::FilterKind::None;
        assert!(s.cmd_filter_active_view(0.0).is_none());
        assert!(s.filtered.is_empty());
    }

    #[test]
    fn filter_command_carries_the_window_data_and_live_flag() {
        let mut s = AppState::default();
        s.workspace.open_channels(&[z("HWA")]);
        s.streams.insert(
            Trace::new(z("HWA"), 950.0, 100.0, vec![1.0; 5000]),
            true,
            1000.0,
        );
        s.workspace.active_mut().filter.kind = crate::backend::FilterKind::Highpass;
        match s.cmd_filter_active_view(1000.0).unwrap() {
            Command::SetDisplayFilter {
                live,
                traces,
                window,
                ..
            } => {
                assert!(live, "the default view follows live data");
                assert_eq!(traces.len(), 1);
                assert!(traces[0].start >= window.start - 0.01);
            }
            c => panic!("{c:?}"),
        }
        match s.cmd_spectrogram(
            z("HWA"),
            TimeWindow::new(960.0, 990.0),
            SpectrogramParams::default(),
            1000.0,
        ) {
            Command::ComputeSpectrogram { traces, .. } => {
                assert_eq!(traces.iter().map(Trace::len).sum::<usize>(), 3001)
            }
            c => panic!("{c:?}"),
        }
    }

    #[test]
    fn live_filtered_packets_append_only_for_the_same_filter() {
        let mut s = AppState::default();
        let f = FilterSettings {
            kind: crate::backend::FilterKind::Bandpass,
            ..Default::default()
        };
        apply(
            &mut s,
            Message::FilteredTraces {
                id: 1,
                filter: f,
                traces: vec![Trace::new(z("HWA"), 0.0, 100.0, vec![0.0; 100])],
            },
            0.0,
        );
        apply(
            &mut s,
            Message::FilteredLive {
                filter: f,
                traces: vec![Trace::new(z("HWA"), 1.0, 100.0, vec![0.0; 50])],
            },
            0.0,
        );
        assert_eq!(s.filtered[&z("HWA")].buffer.total_samples(), 150);
        let other = FilterSettings {
            kind: crate::backend::FilterKind::Lowpass,
            ..f
        };
        apply(
            &mut s,
            Message::FilteredLive {
                filter: other,
                traces: vec![
                    Trace::new(z("HWA"), 1.5, 100.0, vec![0.0; 50]),
                    Trace::new(z("TTN"), 1.5, 100.0, vec![0.0; 50]),
                ],
            },
            0.0,
        );
        assert_eq!(s.filtered[&z("HWA")].buffer.total_samples(), 150);
        assert!(!s.filtered.contains_key(&z("TTN")));
    }

    #[test]
    fn backfill_replies_join_the_live_buffer() {
        let mut s = AppState::default();
        let fdsn = DataSource::Fdsn(crate::backend::default_fdsn_providers()[0].clone());
        assert!(
            s.cmd_backfill(
                fdsn.clone(),
                vec![Nslc::new("IU", "*", "00", "BHZ")],
                TimeWindow::new(0.0, 10.0),
                0.0
            )
            .is_none(),
            "wildcards cannot be backfilled"
        );
        let cmd = s
            .cmd_backfill(fdsn, vec![z("HWA")], TimeWindow::new(0.0, 20.0), 10.0)
            .unwrap();
        match &cmd {
            Command::FetchWaveforms { window, .. } => {
                assert_eq!(*window, TimeWindow::new(0.0, 10.0), "clamped to now");
            }
            other => panic!("{other:?}"),
        }
        let id = cmd.id().unwrap();
        assert_eq!(s.pending.get(&id), Some(&Pending::Backfill));
        apply(
            &mut s,
            Message::Traces {
                id: Some(id),
                live: false,
                traces: vec![Trace::new(z("HWA"), 0.0, 100.0, vec![0.0; 1000])],
            },
            10.0,
        );
        assert!(s.streams.live(&z("HWA")).is_some());
        assert!(s.streams.archive(&z("HWA")).is_none());
        assert_eq!(s.streams.packets_per_second(10.0), 0.0);
        // An ordinary fetch goes to the archive.
        apply(
            &mut s,
            Message::Traces {
                id: Some(999),
                live: false,
                traces: vec![Trace::new(z("TTN"), 0.0, 100.0, vec![0.0; 10])],
            },
            10.0,
        );
        assert!(s.streams.archive(&z("TTN")).is_some());
    }

    #[test]
    fn station_listings_merge() {
        let mut s = with_fixture_stations();
        let nacb = s.stations[&StationId::new("TW", "NACB")].clone();
        // A SeedLink listing: no coordinates, one extra channel.
        let info = Station {
            id: nacb.id.clone(),
            lat: f64::NAN,
            lon: f64::NAN,
            elev_m: 0.0,
            name: String::new(),
            channels: vec![qn_core::ChannelInfo {
                cha: "LHZ".into(),
                ..Default::default()
            }],
        };
        apply(
            &mut s,
            Message::Stations {
                id: None,
                source_name: "EarthScope".into(),
                stations: vec![info],
            },
            0.0,
        );
        let m = &s.stations[&nacb.id];
        assert_eq!((m.lat, m.lon), (nacb.lat, nacb.lon));
        assert_eq!(m.name, nacb.name);
        assert_eq!(m.channels.len(), nacb.channels.len() + 1);
        assert_eq!(s.station_sources[&nacb.id], "EarthScope");
        // Stations without coordinates are not "near" anything.
        let mut lost = nacb.clone();
        lost.id = StationId::new("XX", "LOST");
        lost.lat = f64::NAN;
        s.stations.insert(lost.id.clone(), lost);
        assert!(
            s.stations_by_distance(23.9, 121.6)
                .iter()
                .all(|(st, d)| st.id.sta != "LOST" && d.is_finite())
        );
    }

    #[test]
    fn link_stats_are_kept_per_source() {
        let mut s = AppState::default();
        let stats = LinkStats {
            packets: 10,
            packets_per_s: 2.0,
            latency_median_s: 3.5,
            latency_max_s: 9.0,
            dropped: 0,
        };
        apply(
            &mut s,
            Message::StreamStats {
                source_name: "EarthScope".into(),
                stats,
            },
            0.0,
        );
        assert_eq!(s.link_stats["EarthScope"], stats);
    }

    #[test]
    fn autopick_uses_active_view() {
        let mut s = AppState::default();
        assert!(
            s.cmd_autopick(PickMethod::StaLta, PickParams::default(), 0.0)
                .is_none()
        );
        s.workspace.open_channels(&[z("HWA")]);
        s.stations.insert(
            StationId::new("TW", "HWA"),
            qn_core::Station::new("TW", "HWA", 23.97, 121.6, 10.0),
        );
        match s
            .cmd_autopick(PickMethod::PhaseNet, PickParams::default(), 500.0)
            .unwrap()
        {
            Command::AutoPick {
                channels,
                window,
                method,
                stations,
                ..
            } => {
                assert_eq!(channels, vec![z("HWA")]);
                assert_eq!(window, TimeWindow::new(380.0, 500.0));
                assert_eq!(method, PickMethod::PhaseNet);
                assert_eq!(stations.len(), 1);
                assert_eq!(stations[0].id.sta, "HWA");
            }
            c => panic!("unexpected {c:?}"),
        }
    }

    #[test]
    fn misc_messages() {
        let mut s = AppState::default();
        apply(
            &mut s,
            Message::Log {
                level: LogLevel::Warn,
                text: "w".into(),
            },
            0.0,
        );
        assert_eq!(s.notify.log_entries().len(), 1);
        assert!(s.notify.toasts().is_empty());
        apply(
            &mut s,
            Message::Catalog {
                id: 1,
                entries: vec![CatalogEntry {
                    id: "us7000twdk".into(),
                    time: 0.0,
                    lat: 22.662,
                    lon: 121.1634,
                    depth_km: 10.0,
                    magnitude: Some(4.2),
                    mag_type: Some("mb".into()),
                    region: "76 km ENE of Donggang, Taiwan".into(),
                    provider: "USGS".into(),
                }],
            },
            0.0,
        );
        assert_eq!(s.catalog.len(), 1);
        let arr = TheoreticalArrival {
            station: StationId::new("TW", "HWA"),
            phase: Phase::P,
            time: 1.0,
        };
        apply(
            &mut s,
            Message::TheoreticalArrivals {
                id: None,
                arrivals: vec![arr],
            },
            0.0,
        );
        assert_eq!(s.theoretical.len(), 1);
        let grid = spec_grid(z("HWA"));
        apply(&mut s, Message::Spectrogram { id: 1, grid }, 0.0);
        assert!(s.spectrograms.contains_key(&z("HWA")));
        s.new_event();
        assert!(s.event.picks.is_empty() && s.theoretical.is_empty());
    }

    fn spec_grid(nslc: Nslc) -> SpectrogramGrid {
        SpectrogramGrid {
            nslc,
            t0: 0.0,
            dt: 1.0,
            f0: 1.0,
            df: 1.0,
            n_time: 2,
            n_freq: 1,
            db: vec![0.0, 1.0],
        }
    }

    #[test]
    fn spectrogram_reply_clears_only_the_matching_pending_request() {
        let mut s = AppState::default();
        let view = s.workspace.active().unwrap().id;
        let other = s.workspace.new_view(
            String::new(),
            vec![z("TTN")],
            workspace::ViewWindow::Live { span_s: 60.0 },
        );
        let hwa = TimeWindow::new(10.0, 70.0);
        s.note_spectrogram_request(view, 7, z("HWA"), hwa, 10.0);
        s.note_spectrogram_request(other, 8, z("TTN"), TimeWindow::new(0.0, 30.0), 10.0);
        apply(
            &mut s,
            Message::Spectrogram {
                id: 7,
                grid: spec_grid(z("HWA")),
            },
            11.0,
        );
        assert!(!s.spectrogram_pending.contains_key(&(view, z("HWA"))));
        assert_eq!(s.spectrogram_pending[&(other, z("TTN"))].id, 8);
        let held = &s.view_spectrograms[&(view, z("HWA"))];
        assert_eq!(held.grid.nslc, z("HWA"));
        assert_eq!((held.t0, held.t1), (hwa.start, hwa.end));
        assert!((held.window_len - hwa.duration()).abs() < 1e-9);
        assert!(s.spectrograms.contains_key(&z("HWA")));
        assert!(!s.view_spectrograms.contains_key(&(other, z("TTN"))));
    }

    #[test]
    fn a_spectrogram_with_no_data_yet_ends_quietly() {
        let mut s = AppState::default();
        let view = s.workspace.active().unwrap().id;
        s.note_spectrogram_request(view, 4, z("HWA"), TimeWindow::new(0.0, 10.0), 0.0);
        apply(&mut s, Message::Done { id: 4 }, 1.0);
        assert!(s.spectrogram_pending.is_empty(), "it can be asked again");
        assert_eq!(s.notify.unread(), (0, 0), "no warning or error is raised");
    }

    #[test]
    fn spectrogram_error_clears_the_pending_request() {
        let mut s = AppState::default();
        let view = s.workspace.active().unwrap().id;
        s.note_spectrogram_request(view, 4, z("HWA"), TimeWindow::new(0.0, 10.0), 0.0);
        apply(
            &mut s,
            Message::Error {
                id: Some(4),
                text: "no data".into(),
            },
            1.0,
        );
        assert!(s.spectrogram_pending.is_empty());
        assert!(s.view_spectrograms.is_empty());
        assert!(s.spectrograms.is_empty());
        s.note_spectrogram_request(view, 5, z("HWA"), TimeWindow::new(0.0, 10.0), 1.0);
        apply(
            &mut s,
            Message::Error {
                id: Some(99),
                text: "other".into(),
            },
            2.0,
        );
        assert_eq!(s.spectrogram_pending[&(view, z("HWA"))].id, 5);
        apply(
            &mut s,
            Message::Error {
                id: None,
                text: "loose".into(),
            },
            3.0,
        );
        assert_eq!(s.spectrogram_pending[&(view, z("HWA"))].id, 5);
    }

    #[test]
    fn stale_spectrogram_reply_does_not_replace_the_newer_request() {
        let mut s = AppState::default();
        let view = s.workspace.active().unwrap().id;
        s.note_spectrogram_request(view, 1, z("HWA"), TimeWindow::new(0.0, 30.0), 0.0);
        s.note_spectrogram_request(view, 2, z("HWA"), TimeWindow::new(50.0, 80.0), 1.0);
        s.note_spectrogram_request(view, 3, z("TTN"), TimeWindow::new(0.0, 10.0), 1.0);
        assert_eq!(s.spectrogram_pending[&(view, z("HWA"))].id, 2);
        assert_eq!(s.spectrogram_pending[&(view, z("TTN"))].id, 3);
        apply(
            &mut s,
            Message::Spectrogram {
                id: 1,
                grid: spec_grid(z("HWA")),
            },
            2.0,
        );
        assert_eq!(
            s.spectrogram_pending[&(view, z("HWA"))].id,
            2,
            "an older reply does not clear the request that replaced it"
        );
        assert!(!s.view_spectrograms.contains_key(&(view, z("HWA"))));
        assert!(s.spectrograms.contains_key(&z("HWA")));
        apply(
            &mut s,
            Message::Spectrogram {
                id: 2,
                grid: spec_grid(z("HWA")),
            },
            3.0,
        );
        assert_eq!(s.spectrogram_pending[&(view, z("TTN"))].id, 3);
        let held = &s.view_spectrograms[&(view, z("HWA"))];
        assert_eq!(held.grid.nslc, z("HWA"));
        assert_eq!((held.t0, held.t1, held.window_len), (50.0, 80.0, 30.0));
    }
}
