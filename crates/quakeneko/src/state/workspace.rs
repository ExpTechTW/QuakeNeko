//! The workspace: open wave views (channels, time window, filter), the helicorder
//! channel and the selected channel. Serialisable so it is restored with the layout.

use qn_core::{Epoch, Nslc};
use serde::{Deserialize, Serialize};

use crate::backend::{FilterSettings, SpectrogramParams, TimeWindow};
use qn_waveview::ColorMap;

/// Identifies a wave view.
pub type ViewId = u64;

/// What time span a wave view shows.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ViewWindow {
    /// Follow the newest data, showing the last `span_s` seconds.
    Live {
        /// Span, s.
        span_s: f64,
    },
    /// A fixed window.
    Fixed(TimeWindow),
}

/// Shortest span a view may zoom to, s.
pub const MIN_SPAN_S: f64 = 0.5;
/// Longest span a view may zoom to, s.
pub const MAX_SPAN_S: f64 = 86_400.0;

/// How one channel row is drawn. Swarm's view types, one per row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelView {
    /// A waveform.
    #[default]
    Wave,
    /// Amplitude spectrum of the visible window.
    Spectra,
    /// Spectrogram aligned to the shared time axis.
    Spectrogram,
    /// Z–N, Z–E and N–E hodograms.
    ParticleMotion,
}

impl ChannelView {
    /// Every view type, in toolbar order.
    pub const ALL: [ChannelView; 4] = [
        ChannelView::Wave,
        ChannelView::Spectra,
        ChannelView::Spectrogram,
        ChannelView::ParticleMotion,
    ];

    /// i18n key of the short label.
    pub fn i18n_key(self) -> &'static str {
        match self {
            ChannelView::Wave => "waves.view_wave",
            ChannelView::Spectra => "waves.view_spectra",
            ChannelView::Spectrogram => "waves.view_spectrogram",
            ChannelView::ParticleMotion => "waves.view_particle",
        }
    }

    /// i18n key of the toolbar tooltip.
    pub fn tip_key(self) -> &'static str {
        match self {
            ChannelView::Wave => "tip.view_wave",
            ChannelView::Spectra => "tip.view_spectra",
            ChannelView::Spectrogram => "tip.view_spectrogram",
            ChannelView::ParticleMotion => "tip.view_particle",
        }
    }
}

/// Spectrogram row settings. Defaults are Swarm's.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectrogramOptions {
    /// FFT window length, s.
    pub window_s: f64,
    /// Overlap fraction.
    pub overlap: f64,
    /// Lowest frequency shown, Hz.
    pub fmin: f64,
    /// Highest frequency shown, Hz.
    pub fmax: f64,
    /// Colour scale minimum, dB, used when [`Self::auto_db`] is off.
    pub db_min: f32,
    /// Colour scale maximum, dB.
    pub db_max: f32,
    /// Stretch the colour scale to the grid instead of [`Self::db_min`]–[`Self::db_max`].
    pub auto_db: bool,
    /// The user chose a fixed colour range. Older files that still have the
    /// historical 20–120 dB default migrate to [`Self::auto_db`].
    pub db_range_custom: bool,
    /// Colour by log power (the grid is already in dB).
    pub log_power: bool,
    /// Colour map.
    pub colormap: ColorMap,
}

impl Default for SpectrogramOptions {
    fn default() -> Self {
        Self {
            window_s: 2.56,
            overlap: 0.859375,
            fmin: 0.0,
            fmax: 25.0,
            db_min: 20.0,
            db_max: 120.0,
            auto_db: true,
            db_range_custom: false,
            log_power: true,
            colormap: ColorMap::Viridis,
        }
    }
}

impl SpectrogramOptions {
    /// Parameters sent to the spectrogram worker.
    pub fn params(self) -> SpectrogramParams {
        SpectrogramParams {
            window_s: self.window_s,
            overlap: self.overlap,
            fmin: self.fmin,
            fmax: self.fmax,
            log_freq: false,
        }
    }
}

/// Spectra row settings. Defaults are Swarm's (log frequency and log power).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpectraOptions {
    /// Logarithmic frequency axis.
    pub log_freq: bool,
    /// Logarithmic amplitude axis.
    pub log_power: bool,
}

impl Default for SpectraOptions {
    fn default() -> Self {
        Self {
            log_freq: true,
            log_power: true,
        }
    }
}

/// One wave view (a stack of channels sharing a time axis).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaveView {
    /// Identifier.
    pub id: ViewId,
    /// Tab title.
    pub title: String,
    /// Channels, top to bottom.
    pub channels: Vec<Nslc>,
    /// View type of each channel, parallel to [`Self::channels`].
    pub channel_views: Vec<ChannelView>,
    /// Time window.
    pub window: ViewWindow,
    /// Display filter.
    pub filter: FilterSettings,
    /// Draw predicted arrivals.
    pub show_theoretical: bool,
    /// Spectrogram row settings.
    pub spectrogram: SpectrogramOptions,
    /// Spectra row settings.
    pub spectra: SpectraOptions,
    /// Legacy strip flag. Loaded from older layouts and consumed by [`WaveView::migrate_views`].
    #[serde(default, skip_serializing)]
    pub show_spectrogram: bool,
}

impl Default for WaveView {
    fn default() -> Self {
        Self {
            id: 1,
            title: String::new(),
            channels: Vec::new(),
            channel_views: Vec::new(),
            window: ViewWindow::Live { span_s: 120.0 },
            filter: FilterSettings::default(),
            show_theoretical: true,
            spectrogram: SpectrogramOptions::default(),
            spectra: SpectraOptions::default(),
            show_spectrogram: false,
        }
    }
}

impl WaveView {
    /// Whether the view follows live data.
    pub fn is_live(&self) -> bool {
        matches!(self.window, ViewWindow::Live { .. })
    }

    /// The concrete window, given the clock. A live view ends at `live_end`.
    /// A fixed view keeps its span and is shifted back when it would end later.
    pub fn resolve(&self, live_end: Epoch) -> TimeWindow {
        match self.window {
            ViewWindow::Live { span_s } => TimeWindow::ending_at(live_end, span_s),
            ViewWindow::Fixed(w) => w.not_after(live_end),
        }
    }

    /// Keeps [`Self::channel_views`] the same length as [`Self::channels`], padding with waves.
    pub fn align_views(&mut self) {
        if self.channel_views.len() < self.channels.len() {
            self.channel_views
                .resize(self.channels.len(), ChannelView::Wave);
        } else if self.channel_views.len() > self.channels.len() {
            self.channel_views.truncate(self.channels.len());
        }
    }

    /// The row type at `index`, or a waveform when the lists have not been aligned yet.
    pub fn view_at(&self, index: usize) -> ChannelView {
        self.channel_views
            .get(index)
            .copied()
            .unwrap_or(ChannelView::Wave)
    }

    /// The one type shared by `selected` (or by every row when `selected` is empty).
    /// `None` when those rows differ, or when the view has no channels.
    pub fn uniform_view(&self, selected: &[Nslc]) -> Option<ChannelView> {
        let mut kinds = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, c)| selected.is_empty() || selected.contains(c))
            .map(|(i, _)| self.view_at(i));
        let first = kinds.next()?;
        kinds.all(|k| k == first).then_some(first)
    }

    /// Sets the view type of `selected`, or of every row when `selected` is empty.
    pub fn set_channel_views(&mut self, selected: &[Nslc], kind: ChannelView) {
        self.align_views();
        if selected.is_empty() {
            for v in &mut self.channel_views {
                *v = kind;
            }
            return;
        }
        for (c, v) in self.channels.iter().zip(self.channel_views.iter_mut()) {
            if selected.contains(c) {
                *v = kind;
            }
        }
    }

    /// Turns a saved strip into one spectrogram row: the selected channel, or the first.
    pub fn migrate_views(&mut self, selected: Option<&Nslc>) {
        let legacy = self.show_spectrogram;
        self.align_views();
        if legacy {
            let i = selected
                .and_then(|n| self.channels.iter().position(|c| c == n))
                .unwrap_or(0);
            if let Some(v) = self.channel_views.get_mut(i) {
                *v = ChannelView::Spectrogram;
            }
            self.show_spectrogram = false;
        }
        self.migrate_db_range();
    }

    /// Saved views that still have the old 20–120 dB default switch to auto.
    /// A range the user actually chose stays fixed.
    fn migrate_db_range(&mut self) {
        let s = &mut self.spectrogram;
        if s.db_range_custom {
            return;
        }
        if !s.auto_db && (s.db_min - 20.0).abs() < 1e-3 && (s.db_max - 120.0).abs() < 1e-3 {
            s.auto_db = true;
        }
        s.db_range_custom = !s.auto_db;
    }

    /// Adds channels at the bottom, skipping ones already shown; returns how many were added.
    pub fn add_channels(&mut self, nslcs: &[Nslc]) -> usize {
        self.align_views();
        let mut n = 0;
        for c in nslcs {
            if !self.channels.contains(c) {
                self.channels.push(c.clone());
                self.channel_views.push(ChannelView::Wave);
                n += 1;
            }
        }
        n
    }

    /// Removes a channel; returns whether it was shown.
    pub fn remove_channel(&mut self, nslc: &Nslc) -> bool {
        self.align_views();
        let Some(i) = self.channels.iter().position(|c| c == nslc) else {
            return false;
        };
        self.channels.remove(i);
        self.channel_views.remove(i);
        true
    }

    /// Moves a channel up (`delta < 0`) or down.
    pub fn move_channel(&mut self, nslc: &Nslc, delta: isize) {
        self.align_views();
        if let Some(i) = self.channels.iter().position(|c| c == nslc) {
            let j = (i as isize + delta).clamp(0, self.channels.len() as isize - 1) as usize;
            let c = self.channels.remove(i);
            let kind = self.channel_views.remove(i);
            self.channels.insert(j, c);
            self.channel_views.insert(j, kind);
        }
    }

    /// Moves the channel at `from` so it ends up at `to`.
    pub fn reorder(&mut self, from: usize, to: usize) {
        self.align_views();
        if from >= self.channels.len() || from == to {
            return;
        }
        let to = to.min(self.channels.len() - 1);
        let c = self.channels.remove(from);
        let kind = self.channel_views.remove(from);
        self.channels.insert(to, c);
        self.channel_views.insert(to, kind);
    }

    /// Zooms by `factor` (< 1 zooms in). Without an anchor a live view stays live and keeps
    /// its right edge; with one (e.g. the cursor time) the window is scaled about it and fixed.
    pub fn zoom(&mut self, factor: f64, about: Option<Epoch>, live_end: Epoch) {
        let factor = if factor.is_finite() && factor > 0.0 {
            factor
        } else {
            1.0
        };
        match (self.window, about) {
            (ViewWindow::Live { span_s }, None) => {
                self.window = ViewWindow::Live {
                    span_s: (span_s * factor).clamp(MIN_SPAN_S, MAX_SPAN_S),
                };
            }
            (_, anchor) => {
                let w = self.resolve(live_end);
                let a = anchor.unwrap_or(w.centre()).clamp(w.start, w.end);
                let span = (w.duration() * factor).clamp(MIN_SPAN_S, MAX_SPAN_S);
                let left = (a - w.start) / w.duration().max(1e-9);
                let start = a - left * span;
                self.window =
                    ViewWindow::Fixed(TimeWindow::new(start, start + span).not_after(live_end));
            }
        }
    }

    /// Pans by `seconds` (positive = later). A live view becomes fixed.
    /// Panning past the clock keeps the span and pins the right edge there.
    pub fn pan(&mut self, seconds: f64, live_end: Epoch) {
        let w = self.resolve(live_end);
        self.window = ViewWindow::Fixed(
            TimeWindow::new(w.start + seconds, w.end + seconds).not_after(live_end),
        );
    }

    /// Goes back to following live data, keeping the current span.
    pub fn follow_live(&mut self, live_end: Epoch) {
        let span = self
            .resolve(live_end)
            .duration()
            .clamp(MIN_SPAN_S, MAX_SPAN_S);
        self.window = ViewWindow::Live { span_s: span };
    }
}

/// All views and selections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    /// Open wave views.
    pub views: Vec<WaveView>,
    /// The view that keyboard actions and "open" go to.
    pub active_view: Option<ViewId>,
    /// Channel shown by the helicorder.
    pub helicorder: Option<Nslc>,
    /// Selected channel (highlighted in every view; target of channel actions).
    pub selected: Option<Nslc>,
    next_view_id: ViewId,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut w = Self {
            views: Vec::new(),
            active_view: None,
            helicorder: None,
            selected: None,
            next_view_id: 1,
        };
        w.new_view(
            String::new(),
            Vec::new(),
            ViewWindow::Live { span_s: 120.0 },
        );
        w
    }
}

impl Workspace {
    /// Opens a new view and makes it active.
    pub fn new_view(&mut self, title: String, channels: Vec<Nslc>, window: ViewWindow) -> ViewId {
        let id = self
            .next_view_id
            .max(self.views.iter().map(|v| v.id + 1).max().unwrap_or(1));
        self.next_view_id = id + 1;
        let channel_views = vec![ChannelView::Wave; channels.len()];
        self.views.push(WaveView {
            id,
            title,
            channels,
            channel_views,
            window,
            ..Default::default()
        });
        self.active_view = Some(id);
        id
    }

    /// Closes a view; the active view moves to a neighbour.
    pub fn close_view(&mut self, id: ViewId) -> bool {
        let Some(i) = self.views.iter().position(|v| v.id == id) else {
            return false;
        };
        self.views.remove(i);
        if self.active_view == Some(id) {
            self.active_view = self
                .views
                .get(i.min(self.views.len().saturating_sub(1)))
                .map(|v| v.id);
        }
        true
    }

    /// A view by id.
    pub fn view(&self, id: ViewId) -> Option<&WaveView> {
        self.views.iter().find(|v| v.id == id)
    }

    /// A view by id, mutably.
    pub fn view_mut(&mut self, id: ViewId) -> Option<&mut WaveView> {
        self.views.iter_mut().find(|v| v.id == id)
    }

    /// The active view (the first one if none is marked active).
    pub fn active(&self) -> Option<&WaveView> {
        self.active_view
            .and_then(|id| self.view(id))
            .or(self.views.first())
    }

    /// The active view, mutably; creates one if there are none.
    pub fn active_mut(&mut self) -> &mut WaveView {
        if self.views.is_empty() {
            self.new_view(
                String::new(),
                Vec::new(),
                ViewWindow::Live { span_s: 120.0 },
            );
        }
        let id = self
            .active_view
            .filter(|id| self.views.iter().any(|v| v.id == *id))
            .unwrap_or(self.views[0].id);
        self.active_view = Some(id);
        // The id was just validated, so the lookup cannot fail.
        let i = self.views.iter().position(|v| v.id == id).unwrap_or(0);
        &mut self.views[i]
    }

    /// Opens channels in the active view and selects the first; returns how many were added.
    pub fn open_channels(&mut self, nslcs: &[Nslc]) -> usize {
        let n = self.active_mut().add_channels(nslcs);
        if self.selected.is_none() {
            self.selected = nslcs.first().cloned();
        }
        if self.helicorder.is_none() {
            self.helicorder = nslcs
                .iter()
                .find(|n| n.is_vertical())
                .or(nslcs.first())
                .cloned();
        }
        n
    }

    /// Moves the selection `delta` rows within the active view.
    pub fn select_relative(&mut self, delta: isize) {
        let Some(view) = self.active() else { return };
        if view.channels.is_empty() {
            return;
        }
        let len = view.channels.len() as isize;
        let i = self
            .selected
            .as_ref()
            .and_then(|s| view.channels.iter().position(|c| c == s));
        let j = match i {
            Some(i) => (i as isize + delta).clamp(0, len - 1),
            None if delta < 0 => len - 1,
            None => 0,
        };
        self.selected = Some(view.channels[j as usize].clone());
    }

    /// Applies [`WaveView::migrate_views`] to every open view.
    pub fn migrate_views(&mut self) {
        let selected = self.selected.clone();
        for v in &mut self.views {
            v.migrate_views(selected.as_ref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(sta: &str, cha: &str) -> Nslc {
        Nslc::new("TW", sta, "", cha)
    }

    #[test]
    fn default_workspace_has_one_live_view() {
        let w = Workspace::default();
        assert_eq!(w.views.len(), 1);
        assert_eq!(w.active().unwrap().id, w.views[0].id);
        assert!(w.active().unwrap().is_live());
    }

    #[test]
    fn channels_dedupe_move_and_remove() {
        let mut v = WaveView::default();
        assert_eq!(
            v.add_channels(&[n("A", "HHZ"), n("B", "HHZ"), n("A", "HHZ")]),
            2
        );
        assert_eq!(v.add_channels(&[n("B", "HHZ"), n("C", "HHZ")]), 1);
        v.move_channel(&n("C", "HHZ"), -5);
        assert_eq!(v.channels[0], n("C", "HHZ"));
        v.move_channel(&n("C", "HHZ"), 1);
        assert_eq!(v.channels[1], n("C", "HHZ"));
        assert!(v.remove_channel(&n("A", "HHZ")));
        assert!(!v.remove_channel(&n("A", "HHZ")));
        assert_eq!(v.channels.len(), 2);
        assert_eq!(v.channel_views.len(), v.channels.len());
    }

    #[test]
    fn channel_views_follow_the_selection_and_old_strips_migrate() {
        let mut v = WaveView::default();
        v.add_channels(&[n("A", "HHZ"), n("B", "HHZ"), n("C", "HHZ")]);
        let swarm = SpectrogramOptions::default();
        assert!((swarm.overlap - 0.859375).abs() < 1e-12);
        assert_eq!(
            (swarm.fmin, swarm.fmax, swarm.db_min, swarm.db_max),
            (0.0, 25.0, 20.0, 120.0)
        );
        assert!(swarm.auto_db && !swarm.db_range_custom && swarm.log_power);
        assert!(SpectraOptions::default().log_freq && SpectraOptions::default().log_power);

        v.set_channel_views(&[], ChannelView::Spectra);
        assert_eq!(v.uniform_view(&[]), Some(ChannelView::Spectra));
        v.set_channel_views(&[n("A", "HHZ"), n("C", "HHZ")], ChannelView::Spectrogram);
        assert_eq!(v.view_at(0), ChannelView::Spectrogram);
        assert_eq!(v.view_at(1), ChannelView::Spectra);
        assert_eq!(v.view_at(2), ChannelView::Spectrogram);
        assert_eq!(
            v.uniform_view(&[n("A", "HHZ"), n("C", "HHZ")]),
            Some(ChannelView::Spectrogram)
        );
        assert_eq!(v.uniform_view(&[n("A", "HHZ"), n("B", "HHZ")]), None);
        v.set_channel_views(&[n("B", "HHZ")], ChannelView::ParticleMotion);
        v.move_channel(&n("B", "HHZ"), -1);
        assert_eq!(v.channels[0].sta, "B");
        assert_eq!(v.channel_views[0], ChannelView::ParticleMotion);
        v.reorder(0, 2);
        assert_eq!(v.channels[2].sta, "B");
        assert_eq!(v.channel_views[2], ChannelView::ParticleMotion);

        let mut old = WaveView {
            channels: vec![n("A", "HHZ"), n("B", "HHZ")],
            show_spectrogram: true,
            channel_views: Vec::new(),
            ..WaveView::default()
        };
        old.migrate_views(Some(&n("B", "HHZ")));
        assert!(!old.show_spectrogram);
        assert_eq!(
            old.channel_views,
            vec![ChannelView::Wave, ChannelView::Spectrogram]
        );
        let mut first = WaveView {
            channels: vec![n("A", "HHZ")],
            show_spectrogram: true,
            ..WaveView::default()
        };
        first.migrate_views(None);
        assert_eq!(first.channel_views, vec![ChannelView::Spectrogram]);

        let saved = serde_json::to_string(&old).unwrap();
        assert!(!saved.contains("show_spectrogram"));
        let mut value: serde_json::Value = serde_json::from_str(&saved).unwrap();
        value["show_spectrogram"] = serde_json::json!(true);
        value.as_object_mut().unwrap().remove("channel_views");
        let loaded: WaveView = serde_json::from_value(value).unwrap();
        assert!(loaded.show_spectrogram);
        assert!(loaded.channel_views.is_empty());
    }

    #[test]
    fn old_default_db_range_becomes_auto() {
        let mut old = WaveView::default();
        old.spectrogram.auto_db = false;
        old.spectrogram.db_min = 20.0;
        old.spectrogram.db_max = 120.0;
        old.spectrogram.db_range_custom = false;
        old.migrate_views(None);
        assert!(old.spectrogram.auto_db);
        assert!(!old.spectrogram.db_range_custom);

        let mut chosen = WaveView::default();
        chosen.spectrogram.auto_db = false;
        chosen.spectrogram.db_min = 10.0;
        chosen.spectrogram.db_max = 80.0;
        chosen.spectrogram.db_range_custom = false;
        chosen.migrate_views(None);
        assert!(!chosen.spectrogram.auto_db);
        assert!(chosen.spectrogram.db_range_custom);
        assert_eq!(
            (chosen.spectrogram.db_min, chosen.spectrogram.db_max),
            (10.0, 80.0)
        );

        let mut fixed = WaveView::default();
        fixed.spectrogram.auto_db = false;
        fixed.spectrogram.db_min = 20.0;
        fixed.spectrogram.db_max = 120.0;
        fixed.spectrogram.db_range_custom = true;
        fixed.migrate_views(None);
        assert!(!fixed.spectrogram.auto_db);

        let json = r#"{"auto_db":false,"db_min":20.0,"db_max":120.0}"#;
        let opts: SpectrogramOptions = serde_json::from_str(json).unwrap();
        assert!(!opts.auto_db && !opts.db_range_custom);
        let mut view = WaveView {
            spectrogram: opts,
            ..WaveView::default()
        };
        view.migrate_views(None);
        assert!(view.spectrogram.auto_db);
    }

    #[test]
    fn live_zoom_keeps_live_and_anchor_zoom_fixes() {
        let mut v = WaveView::default();
        v.zoom(0.5, None, 1000.0);
        assert_eq!(v.window, ViewWindow::Live { span_s: 60.0 });
        assert_eq!(v.resolve(1000.0), TimeWindow::new(940.0, 1000.0));
        v.zoom(0.5, Some(970.0), 1000.0);
        // Scaled about 970 (the midpoint): [955, 985].
        assert_eq!(v.window, ViewWindow::Fixed(TimeWindow::new(955.0, 985.0)));
        // Zooming in about the right edge keeps that edge on the clock.
        let mut edge = WaveView::default();
        edge.zoom(0.5, Some(1000.0), 1000.0);
        assert_eq!(edge.resolve(1000.0).end, 1000.0);
        // Zooming out about a cursor near the edge cannot run into the future.
        let mut wide = WaveView::default();
        wide.zoom(2.0, Some(999.0), 1000.0);
        let w = wide.resolve(1000.0);
        assert!((w.end - 1000.0).abs() < 1e-6, "t1 {w:?}");
        assert!((w.duration() - 240.0).abs() < 1e-6);
        v.zoom(1e-9, Some(970.0), 1000.0);
        assert!((v.resolve(0.0).duration() - MIN_SPAN_S).abs() < 1e-9);
        v.zoom(f64::NAN, None, 0.0);
        assert!((v.resolve(0.0).duration() - MIN_SPAN_S).abs() < 1e-9);
    }

    #[test]
    fn pan_and_follow_live() {
        let mut v = WaveView::default();
        v.pan(-30.0, 1000.0);
        assert_eq!(v.window, ViewWindow::Fixed(TimeWindow::new(850.0, 970.0)));
        assert!(!v.is_live());
        v.pan(1_000.0, 1000.0);
        let w = v.resolve(1000.0);
        assert!((w.end - 1000.0).abs() < 1e-6, "pan right stays at now");
        assert!((w.duration() - 120.0).abs() < 1e-6);
        v.follow_live(2000.0);
        assert_eq!(v.window, ViewWindow::Live { span_s: 120.0 });
    }

    #[test]
    fn views_open_close_and_activate() {
        let mut w = Workspace::default();
        let first = w.views[0].id;
        let second = w.new_view(
            "Event".into(),
            vec![],
            ViewWindow::Fixed(TimeWindow::new(0.0, 10.0)),
        );
        assert_ne!(first, second);
        assert_eq!(w.active_view, Some(second));
        assert!(w.close_view(second));
        assert_eq!(w.active_view, Some(first));
        assert!(!w.close_view(second));
        assert!(w.close_view(first));
        assert!(w.active().is_none());
        // active_mut recreates a view.
        w.active_mut().title = "New".into();
        assert_eq!(w.views.len(), 1);
        assert!(w.views[0].id > second);
    }

    #[test]
    fn open_channels_sets_selection_and_helicorder() {
        let mut w = Workspace::default();
        assert_eq!(w.open_channels(&[n("A", "HHN"), n("A", "HHZ")]), 2);
        assert_eq!(w.selected, Some(n("A", "HHN")));
        assert_eq!(w.helicorder, Some(n("A", "HHZ")));
        w.select_relative(1);
        assert_eq!(w.selected, Some(n("A", "HHZ")));
        w.select_relative(5);
        assert_eq!(w.selected, Some(n("A", "HHZ")));
        w.select_relative(-1);
        assert_eq!(w.selected, Some(n("A", "HHN")));
        w.selected = None;
        w.select_relative(-1);
        assert_eq!(w.selected, Some(n("A", "HHZ")));
    }

    #[test]
    fn workspace_serialises() {
        let mut w = Workspace::default();
        w.open_channels(&[n("A", "HHZ")]);
        let json = serde_json::to_string(&w).unwrap();
        let back: Workspace = serde_json::from_str(&json).unwrap();
        assert_eq!(back, w);
        let partial: Workspace = serde_json::from_str("{}").unwrap();
        assert_eq!(partial.views.len(), 1); // missing fields come from the default workspace
    }
}
