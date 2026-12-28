//! Event and workspace commands: picks, scope, undo, save, open and export.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use qn_core::{Epoch, Nslc, Phase, Pick};

use crate::event::{
    EditResult, EventSession, MessageView, Reference, SCOPE_PICK_POST_S, SCOPE_PICK_PRE_S, Scope,
    nearest_station_channels, with_all_components,
};
use crate::saved::{ExportFormat, SavedEventsView};
use crate::time_axis::TimeView;
use crate::viewport::{DisplayOptions, RowKind, RowSpec, TimeWindow, ViewportSpec, clamp_to_now};

use super::api::EngineEvent;
use super::streams::sort_unique;
use super::{Actor, SCOPE_VIEWPORT};

/// Scope before a catalogue origin.
const CATALOG_PRE_S: f64 = 30.0;
/// Scope after a catalogue origin.
const CATALOG_POST_S: f64 = 150.0;
/// A catalogue event's scope holds this many stations nearest the epicentre.
const CATALOG_STATIONS: usize = 10;

impl Actor {
    pub(super) fn circle_model(&self) -> Option<Arc<qn_velocity::LayeredModel>> {
        self.resolve_1d().ok().map(|resolved| resolved.layered)
    }

    /// Shows `message` with the event.
    pub(super) fn say(&mut self, message: MessageView) {
        self.session.set_message(message);
        self.emit_event();
    }

    /// Ends the waiting or running job with `message`, and shows it. A
    /// magnitude run waiting or measuring is dropped.
    pub(super) fn fail(&mut self, message: MessageView) {
        self.drop_measuring();
        self.far = None;
        self.depth.drop_run();
        self.session.fail(message);
        self.emit_event();
    }

    pub(super) fn emit_event(&mut self) {
        let mut view = self.session.view();
        view.global_stations.block = self.global_stations_block();
        if let Some(origin) = view.origin.as_mut()
            && let Some(depth_km) = origin.depth_km
            && let Some(layered) = self.circle_model()
        {
            for arrival in &mut origin.arrivals {
                let Some(dist_km) = arrival.distance_km else {
                    continue;
                };
                let Some(phase) = arrival.phase.as_deref().and_then(|p| match p {
                    "P" => Some(Phase::P),
                    "S" => Some(Phase::S),
                    _ => None,
                }) else {
                    continue;
                };
                let elev_km = Nslc::parse(&arrival.nslc)
                    .and_then(|n| self.stations.iter().find(|s| n.is_station(&s.id)))
                    .map_or(0.0, qn_core::Station::elev_km);
                let r = qn_pipeline::locate::circle_radius(
                    &layered,
                    phase,
                    dist_km,
                    depth_km,
                    elev_km,
                    arrival.residual.unwrap_or(0.0),
                );
                arrival.radius_km = (r.is_finite() && r > 0.0).then_some(r);
            }
        }
        self.emit(EngineEvent::EventChanged(Box::new(view)));
    }

    pub(super) fn finish_edit(&mut self, result: EditResult) {
        self.finish_history(
            result == EditResult::Applied,
            MessageView::new("event.no_such_pick"),
        );
    }

    pub(super) fn finish_history(&mut self, applied: bool, empty: MessageView) {
        if applied {
            self.viewports.note_event();
        } else {
            self.session.set_message(empty);
        }
        self.emit_event();
        if applied {
            self.emit_frames();
        }
    }

    /// Points the engine's own viewport at the scope, so its data is loaded.
    /// No scope, or no channels, removes it.
    pub(super) fn sync_scope(&mut self) {
        let spec = self
            .session
            .scope()
            .filter(|scope| !scope.channels.is_empty())
            .map(|scope| ViewportSpec {
                id: SCOPE_VIEWPORT.into(),
                rows: scope
                    .channels
                    .iter()
                    .map(|nslc| RowSpec {
                        nslc: nslc.clone(),
                        kind: RowKind::Wave,
                        spectro_window_s: None,
                    })
                    .collect(),
                window: TimeWindow::Fixed {
                    t0: scope.t0,
                    t1: scope.t1,
                },
                px_width: 800.0,
                display: DisplayOptions::default(),
            });
        match spec {
            Some(spec) => {
                let _ = self.viewports.set_hidden(spec);
            }
            None => {
                self.viewports.remove(SCOPE_VIEWPORT);
            }
        }
        self.refresh_viewports(self.clock.now());
    }

    pub(super) fn grow_scope_after(&mut self, result: EditResult, nslc: &Nslc) {
        if result != EditResult::Applied {
            return;
        }
        let now = self.clock.now();
        if self.session.grow_scope(nslc, &self.subscribed, now) {
            self.sync_scope();
        }
    }

    /// Emits the event and redraws its picks after the event was replaced.
    pub(super) fn event_replaced(&mut self) {
        self.sync_scope();
        self.viewports.note_event();
        self.emit_event();
        self.emit_frames();
    }

    /// A pick edit by id: refused while a job runs, then sent like any edit.
    pub(super) fn pick_edit(&mut self, edit: impl FnOnce(&mut EventSession) -> EditResult) {
        if self.refuse_if_busy() {
            return;
        }
        let result = edit(&mut self.session);
        self.finish_edit(result);
    }

    /// [`pick_edit`](Self::pick_edit) that then grows the scope over pick
    /// `id` (moved, or taken into the current event).
    pub(super) fn pick_edit_growing(
        &mut self,
        id: &str,
        edit: impl FnOnce(&mut EventSession) -> EditResult,
    ) {
        if self.refuse_if_busy() {
            return;
        }
        let result = edit(&mut self.session);
        if let Some(nslc) = self
            .session
            .workspace()
            .pick(id)
            .map(|entry| entry.pick.nslc.clone())
        {
            self.grow_scope_after(result, &nslc);
        }
        self.finish_edit(result);
    }

    /// Adds an empty event and makes it current. The scope stays.
    pub(super) fn new_event(&mut self) {
        self.abandon_job();
        self.session.new_event();
        self.event_replaced();
    }

    fn no_such_event(&mut self, id: &str) {
        self.say(MessageView::new("event.no_such_event").arg("id", id));
    }

    pub(super) fn select_event(&mut self, id: &str) {
        if self.refuse_if_busy() {
            return;
        }
        if !self.session.select_event(id) {
            self.no_such_event(id);
            return;
        }
        self.scope_to_current(None);
        self.event_replaced();
    }

    pub(super) fn remove_event(&mut self, id: &str, keep_picks: bool) {
        if self.refuse_if_busy() {
            return;
        }
        let was_current = self.session.current_id() == id;
        if !self.session.remove_event(id, keep_picks) {
            self.no_such_event(id);
            return;
        }
        if was_current {
            self.scope_to_current(None);
        }
        self.event_replaced();
    }

    /// Starts over: a running job is dropped like for a new event.
    pub(super) fn clear_workspace(&mut self) {
        self.abandon_job();
        self.session.clear_workspace();
        self.event_replaced();
    }

    /// The current event's scope (DESIGN.md "Workspace"): every streamed
    /// component of its picked stations (and, for a catalogue event, of the
    /// ten stations nearest the epicentre) over `origin − 30 s .. origin +
    /// 150 s`, else `first pick − 60 s .. last pick + 120 s`, else the
    /// catalogue time `− 30 s .. + 150 s`, clamped so it ends at now. `None`
    /// when the event has nothing that places it in time.
    pub(super) fn current_scope(&self) -> Option<Scope> {
        let ws = self.session.workspace();
        let event = ws.current();
        let picks: Vec<&Pick> = ws.event_picks(&event.id).map(|entry| &entry.pick).collect();
        let times: Vec<Epoch> = picks
            .iter()
            .map(|pick| pick.time)
            .filter(|t| t.is_finite())
            .collect();
        let origin_time = event
            .origin
            .as_ref()
            .map(|origin| origin.hypo.time)
            .filter(|t| t.is_finite());
        let first = times.iter().copied().reduce(f64::min);
        let last = times.iter().copied().reduce(f64::max);
        let (t0, t1) = match (origin_time, first, last, event.reference.as_ref()) {
            (Some(t), ..) => (t - CATALOG_PRE_S, t + CATALOG_POST_S),
            (None, Some(first), Some(last), _) => {
                (first - SCOPE_PICK_PRE_S, last + SCOPE_PICK_POST_S)
            }
            (None, _, _, Some(reference)) => (
                reference.time - CATALOG_PRE_S,
                reference.time + CATALOG_POST_S,
            ),
            _ => return None,
        };
        let view = clamp_to_now(TimeView { t0, t1 }, self.clock.now());
        let picked: Vec<Nslc> = picks.iter().map(|pick| pick.nslc.clone()).collect();
        let mut channels = with_all_components(picked, &self.subscribed);
        sort_unique(&mut channels);
        if let Some(reference) = &event.reference {
            let nearest = nearest_station_channels(
                &self.stations,
                &self.subscribed,
                reference.lat,
                reference.lon,
                CATALOG_STATIONS,
            );
            for channel in nearest {
                if !channels.contains(&channel) {
                    channels.push(channel);
                }
            }
        }
        Some(Scope {
            t0: view.t0,
            t1: view.t1,
            channels,
        })
    }

    /// Points the scope at the current event; `fallback` when the event has
    /// nothing that places it in time; otherwise the scope stays.
    pub(super) fn scope_to_current(&mut self, fallback: Option<Scope>) {
        if let Some(scope) = self.current_scope().or(fallback) {
            self.session.set_scope(Some(scope));
        }
    }

    pub(super) fn auto_pick(&mut self, channels: Vec<Nslc>, t0: Epoch, t1: Epoch) {
        // The magnitude run gives way to the auto-pick, which locks.
        self.supersede_magnitudes();
        if channels.is_empty() {
            self.fail(MessageView::new("event.no_channels"));
            return;
        }
        if !(t0.is_finite() && t1.is_finite()) {
            self.fail(
                MessageView::new("event.error").arg("text", "auto-pick window is not finite"),
            );
            return;
        }
        let channels = with_all_components(channels, &self.subscribed);
        let view = clamp_to_now(TimeView { t0, t1 }, self.effective_now());
        self.session.set_scope(Some(Scope {
            t0: view.t0,
            t1: view.t1,
            channels,
        }));
        self.sync_scope();
        self.scope_settled.clear();
        self.session.autopick = true;
        // Every branch of the pump emits the event, scope included.
        self.pump_waiting();
    }

    /// A manual engine does not fetch the catalogue: the item comes from
    /// the live engine's, through the shared state (docs/STATE.md, "The earthquake catalogue").
    pub(super) fn load_catalog_event(&mut self, id: String) {
        let own = self
            .catalog
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned();
        let Some(item) = own.or_else(|| {
            self.cfg
                .shared
                .as_ref()
                .and_then(|shared| shared.catalog_item(&id))
        }) else {
            self.say(MessageView::new("event.unknown_catalog_id").arg("id", id));
            return;
        };
        self.abandon_job();
        let reference = Reference {
            catalog_id: item.id,
            time: item.time,
            lat: item.lat,
            lon: item.lon,
            depth_km: item.depth_km,
            magnitude: item.magnitude,
            mag_type: item.mag_type,
            place: item.place,
        };
        self.session.add_reference(reference);
        self.scope_to_current(None);
        self.event_replaced();
    }

    /// A catalogue event loaded before station metadata arrived has no
    /// channels yet. Fill them in now.
    pub(super) fn refill_catalog_scope(&mut self) {
        let Some(reference) = self.session.reference().cloned() else {
            return;
        };
        if self
            .session
            .workspace()
            .event_picks(self.session.current_id())
            .next()
            .is_some()
        {
            return;
        }
        let Some(scope) = self.session.scope().cloned() else {
            return;
        };
        if !scope.channels.is_empty() || self.session.is_busy() {
            return;
        }
        let channels = nearest_station_channels(
            &self.stations,
            &self.subscribed,
            reference.lat,
            reference.lon,
            CATALOG_STATIONS,
        );
        if channels.is_empty() {
            return;
        }
        self.session.set_scope(Some(Scope { channels, ..scope }));
        self.sync_scope();
        self.emit_event();
    }

    fn events_dir(&mut self) -> Option<PathBuf> {
        let dir = self.cfg.events_dir.clone();
        if dir.is_none() {
            self.session
                .set_message(MessageView::new("event.no_events_dir"));
        }
        dir
    }

    /// Writes the current event's file. Returns its full path.
    pub(super) fn save_event(&mut self) -> Option<PathBuf> {
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return None;
        };
        match self.save_current(&dir) {
            Ok(path) => {
                self.emit_event();
                self.emit_saved_events();
                Some(path)
            }
            Err(message) => {
                self.say(message);
                None
            }
        }
    }

    /// Writes the files of the events `ids`; the current event stays the
    /// current one. A running job does not hold this back, unlike
    /// [`Self::select_event`]: it changes no pick and no result. An event
    /// that cannot be written does not keep the others from being saved.
    pub(super) fn save_events(&mut self, ids: &[String]) {
        let Some(dir) = self.events_dir() else {
            self.session
                .answer_save(Some(MessageView::new("event.no_events_dir")));
            self.emit_event();
            return;
        };
        let current = self.session.current_id().to_string();
        let scope = self.session.scope().cloned();
        let mut failed = None;
        for id in ids {
            if !self.session.select_event(id) {
                continue;
            }
            // A saved event names its scope: the one that selecting it gives.
            self.session.set_scope(scope.clone());
            if *id != current {
                self.scope_to_current(None);
            }
            if let Err(message) = self.save_current(&dir) {
                failed.get_or_insert(message);
            }
        }
        self.session.select_event(&current);
        self.session.set_scope(scope);
        self.session.answer_save(failed);
        self.emit_event();
        self.emit_saved_events();
    }

    /// Writes the current event's file and marks the event saved. Returns
    /// the file's full path, or the message that says why there is none.
    fn save_current(&mut self, dir: &Path) -> Result<PathBuf, MessageView> {
        let (name, path) = self
            .write_event_file(dir)
            .map_err(|text| MessageView::new("event.save_failed").arg("text", text))?;
        let message = MessageView::new("event.saved")
            .arg("name", &name)
            .arg("path", path.display());
        self.session.mark_saved(name, message);
        Ok(path)
    }

    fn write_event_file(&mut self, dir: &Path) -> Result<(String, PathBuf), String> {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        let now = self.clock.now();
        let id = self
            .session
            .ensure_id(|| qn_core::time::format(now.floor(), "%Y%m%d%H%M%S"));
        let name = match self.session.path() {
            Some(name) => name.to_string(),
            None => {
                let time = crate::saved::event_time(&self.session.event()).unwrap_or(now);
                crate::saved::unused_name(dir, &crate::saved::file_name(time, &id))
            }
        };
        let path = crate::saved::resolve(dir, &name)?;
        let text = crate::saved::encode(&self.session.event(), &self.session.saved_state())?;
        crate::saved::write_atomic(&path, &text)?;
        Ok((name, path))
    }

    pub(super) fn open_event(&mut self, name: &str) {
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return;
        };
        let read = crate::saved::resolve(&dir, name).and_then(|path| {
            let text = std::fs::read_to_string(&path)
                .map_err(|err| format!("{}: {err}", path.display()))?;
            crate::saved::decode(&text)
        });
        let (event, state) = match read {
            Ok(decoded) => decoded,
            Err(text) => {
                self.say(
                    MessageView::new("event.open_failed")
                        .arg("name", name)
                        .arg("text", text),
                );
                return;
            }
        };
        self.abandon_job();
        let saved_scope = state.scope.clone();
        self.session.add_opened(event, state, name.to_string());
        self.scope_to_current(saved_scope);
        self.session
            .set_message(MessageView::new("event.opened").arg("name", name));
        self.event_replaced();
    }

    pub(super) fn export_event(&mut self, format: ExportFormat) {
        let saved = self.session.path().is_some() && !self.session.is_dirty();
        if !saved && (format == ExportFormat::Json || self.session.path().is_none()) {
            let Some(_) = self.save_event() else {
                return;
            };
        }
        let Some(dir) = self.events_dir() else {
            self.emit_event();
            return;
        };
        let Some(name) = self.session.path().map(str::to_string) else {
            return;
        };
        let written = match format {
            ExportFormat::Json => crate::saved::resolve(&dir, &name),
            ExportFormat::Hypo71 | ExportFormat::Quakeml => {
                let stem = name.strip_suffix(".json").unwrap_or(&name);
                let path = dir.join(format!("{stem}.{}", format.extension()));
                let event = self.session.event();
                let text = if format == ExportFormat::Hypo71 {
                    qn_pipeline::hypo71::hypo71_phase_file(
                        std::slice::from_ref(&event),
                        &qn_pipeline::hypo71::Hypo71Options::default(),
                    )
                    .map_err(|err| err.to_string())
                } else {
                    let flags = self.session.magnitude_flags();
                    Ok(qn_pipeline::quakeml::quakeml_qualified(&[(
                        &event,
                        flags.as_slice(),
                    )]))
                };
                text.and_then(|text| crate::saved::write_atomic(&path, &text))
                    .map(|()| path)
            }
        };
        let message = match written {
            Ok(path) => MessageView::new("event.exported")
                .arg("format", format.name())
                .arg("path", path.display()),
            Err(text) => MessageView::new("event.export_failed")
                .arg("format", format.name())
                .arg("text", text),
        };
        self.say(message);
    }

    pub(super) fn emit_saved_events(&mut self) {
        let dir = self.cfg.events_dir.clone();
        let (items, problems) = dir.as_deref().map(crate::saved::list).unwrap_or_default();
        for message in problems {
            self.problem(message);
        }
        self.emit(EngineEvent::SavedEvents(SavedEventsView {
            dir: dir.map(|dir| dir.display().to_string()).unwrap_or_default(),
            items,
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossbeam_channel::{Receiver, unbounded};

    use super::*;
    use crate::service::{EngineCommand, EngineConfig, ManualClock};

    const NOW: Epoch = 100_000.0;

    /// An actor with no worker threads or sources, on a clock at [`NOW`].
    fn actor() -> (Actor, Receiver<EngineEvent>) {
        let (events, rx) = unbounded();
        let (jobs, _) = unbounded();
        let (analysis_tx, _) = unbounded();
        let analysis = std::thread::spawn(|| {});
        let actor = Actor::new(
            EngineConfig::default(),
            Arc::new(ManualClock::new(NOW)),
            events,
            jobs,
            Vec::new(),
            analysis_tx,
            analysis,
        );
        (actor, rx)
    }

    /// The messages of the event views sent, and how many frames.
    fn sent(rx: &Receiver<EngineEvent>) -> (Vec<Option<MessageView>>, usize) {
        let mut messages = Vec::new();
        let mut frames = 0;
        for event in rx.try_iter() {
            match event {
                EngineEvent::EventChanged(view) => messages.push(view.message),
                EngineEvent::Frame(_) => frames += 1,
                _ => {}
            }
        }
        (messages, frames)
    }

    fn says(key: &str) -> Option<MessageView> {
        Some(MessageView::new(key))
    }

    #[test]
    fn undo_and_redo_with_nothing_to_do_say_so() {
        let (mut actor, rx) = actor();
        actor.on_command(EngineCommand::Undo);
        actor.on_command(EngineCommand::Redo);
        assert_eq!(
            sent(&rx),
            (
                vec![says("event.nothing_to_undo"), says("event.nothing_to_redo")],
                0
            )
        );
    }

    #[test]
    fn edits_of_a_missing_pick_say_so() {
        let (mut actor, rx) = actor();
        actor.on_command(EngineCommand::MovePick {
            id: "p9".into(),
            time: NOW - 10.0,
        });
        actor.on_command(EngineCommand::DeletePick { id: "p9".into() });
        assert_eq!(sent(&rx), (vec![says("event.no_such_pick"); 2], 0));
    }

    #[test]
    fn applied_edits_and_their_undo_keep_the_last_message() {
        let (mut actor, rx) = actor();
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        assert!(actor.viewports.set(ViewportSpec {
            id: "main".into(),
            rows: vec![RowSpec::new(nacb.clone(), RowKind::Wave)],
            window: TimeWindow::Fixed {
                t0: NOW - 60.0,
                t1: NOW,
            },
            px_width: 400.0,
            display: DisplayOptions::default(),
        }));
        actor.on_command(EngineCommand::MovePick {
            id: "p9".into(),
            time: NOW - 10.0,
        });
        actor.on_command(EngineCommand::PlacePick {
            nslc: nacb,
            phase: Phase::P,
            time: NOW - 10.0,
        });
        actor.on_command(EngineCommand::Undo);
        actor.on_command(EngineCommand::Redo);
        actor.on_command(EngineCommand::Redo);
        let (messages, frames) = sent(&rx);
        assert_eq!(
            messages,
            vec![
                says("event.no_such_pick"),
                says("event.no_such_pick"),
                says("event.no_such_pick"),
                says("event.no_such_pick"),
                says("event.nothing_to_redo"),
            ]
        );
        assert_eq!(frames, 1, "the viewport's frame, once: the clock stays");
        assert_eq!(actor.session.workspace().picks().len(), 1);
    }

    #[test]
    fn a_busy_session_refuses_edits() {
        let (mut actor, rx) = actor();
        actor.session.mark_pending("picking");
        actor.on_command(EngineCommand::Undo);
        actor.on_command(EngineCommand::SelectEvent { id: "e1".into() });
        assert_eq!(sent(&rx), (vec![says("event.busy"); 2], 0));
    }

    #[test]
    fn unknown_events_say_so() {
        let (mut actor, rx) = actor();
        actor.select_event("e9");
        actor.remove_event("e9", true);
        actor.load_catalog_event("us7000".into());
        let no_event = Some(MessageView::new("event.no_such_event").arg("id", "e9"));
        assert_eq!(
            sent(&rx),
            (
                vec![
                    no_event.clone(),
                    no_event,
                    Some(MessageView::new("event.unknown_catalog_id").arg("id", "us7000")),
                ],
                0
            )
        );
    }

    #[test]
    fn auto_pick_without_channels_or_a_finite_window_fails() {
        let (mut actor, rx) = actor();
        actor.session.autopick = true;
        actor.auto_pick(Vec::new(), NOW - 60.0, NOW);
        assert!(!actor.session.autopick, "a failure ends the job");
        actor.auto_pick(vec![Nslc::new("TW", "NACB", "", "BHZ")], f64::NAN, NOW);
        assert_eq!(
            sent(&rx),
            (
                vec![
                    says("event.no_channels"),
                    Some(
                        MessageView::new("event.error")
                            .arg("text", "auto-pick window is not finite")
                    ),
                ],
                0
            )
        );
        assert!(actor.session.scope().is_none());
    }

    #[test]
    fn without_an_events_folder_save_open_and_export_say_so() {
        let (mut actor, rx) = actor();
        assert!(actor.save_event().is_none());
        actor.open_event("x.json");
        actor.export_event(ExportFormat::Hypo71);
        assert_eq!(sent(&rx), (vec![says("event.no_events_dir"); 3], 0));
    }

    #[test]
    fn a_save_that_cannot_write_says_why() {
        let dir = std::env::temp_dir().join(format!("qn-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("file");
        std::fs::write(&blocker, b"not a folder").unwrap();
        let (mut actor, rx) = actor();
        actor.cfg.events_dir = Some(blocker.join("events"));
        assert!(actor.save_event().is_none());
        let (messages, frames) = sent(&rx);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(frames, 0);
        let [Some(message)] = messages.as_slice() else {
            panic!("one message, got {messages:?}");
        };
        assert_eq!(message.key, "event.save_failed");
        assert!(message.args["text"].contains("events"));
    }

    /// An actor with two unsaved events, one pick each: the ids `[older,
    /// current]`, and the folder the events are saved in, empty.
    fn two_unsaved(name: &str) -> (Actor, Receiver<EngineEvent>, [String; 2], PathBuf) {
        let dir = std::env::temp_dir().join(format!("qn-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut actor, rx) = actor();
        actor.cfg.events_dir = Some(dir.clone());
        let mut ids = Vec::new();
        for (station, time) in [("NACB", NOW - 5000.0), ("TWGB", NOW - 1000.0)] {
            actor.on_command(EngineCommand::NewEvent);
            actor.on_command(EngineCommand::PlacePick {
                nslc: Nslc::new("TW", station, "", "BHZ"),
                phase: Phase::P,
                time,
            });
            ids.push(actor.session.current_id().to_string());
        }
        let _ = sent(&rx);
        (actor, rx, ids.try_into().unwrap(), dir)
    }

    fn unsaved(actor: &Actor) -> Vec<String> {
        let events = actor.session.view().events;
        events
            .into_iter()
            .filter(|event| event.dirty)
            .map(|event| event.id)
            .collect()
    }

    /// The review desk saves its events before it closes, whatever runs.
    #[test]
    fn several_events_are_saved_while_a_job_runs() {
        let (mut actor, rx, ids, dir) = two_unsaved("save-events");
        assert_eq!(unsaved(&actor), ids);
        let scope = actor.session.scope().cloned();
        actor.session.mark_pending("magnitude");
        let mut asked = ids.to_vec();
        asked.push("e99".into());
        actor.on_command(EngineCommand::SaveEvents { ids: asked });

        assert!(unsaved(&actor).is_empty());
        let view = actor.session.view();
        assert_eq!((view.saves, view.save_failure), (1, None));
        assert_eq!(actor.session.current_id(), ids[1]);
        assert_eq!(actor.session.scope().cloned(), scope);
        assert!(actor.session.is_busy(), "the job goes on");
        let (messages, _) = sent(&rx);
        assert_eq!(messages.len(), 1, "one view, with every event saved");
        assert_eq!(messages[0].as_ref().unwrap().key, "event.saved");

        // Each file holds its own event, with the scope of that event.
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        files.sort();
        let read: Vec<(String, f64, Scope)> = files
            .iter()
            .map(|path| crate::saved::decode(&std::fs::read_to_string(path).unwrap()).unwrap())
            .map(|(event, state)| {
                let pick = &event.picks[0];
                (pick.nslc.sta.to_string(), pick.time, state.scope.unwrap())
            })
            .collect();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!((read[0].0.as_str(), read[0].1), ("NACB", NOW - 5000.0));
        assert_eq!((read[1].0.as_str(), read[1].1), ("TWGB", NOW - 1000.0));
        // The older event's own window; the current one's is the session's.
        let (_, time, own) = &read[0];
        assert!(own.t0 < *time && *time < own.t1, "{time}: {own:?}");
        assert!(own.t1 < read[1].1, "{own:?}");
        assert_eq!(Some(&read[1].2), scope.as_ref());
    }

    #[test]
    fn an_event_that_cannot_be_written_does_not_keep_the_others_from_it() {
        let (mut actor, rx, ids, dir) = two_unsaved("save-some");
        actor.session.select_event(&ids[0]);
        let written = actor.save_event().unwrap();
        actor.on_command(EngineCommand::MovePick {
            id: actor.session.workspace().picks()[0].id.clone(),
            time: NOW - 4990.0,
        });
        assert_eq!(unsaved(&actor), ids);
        let _ = sent(&rx);
        // A folder in the place of the first event's file.
        std::fs::remove_file(&written).unwrap();
        std::fs::create_dir_all(written.join("in the way")).unwrap();
        actor.on_command(EngineCommand::SaveEvents { ids: ids.to_vec() });
        let left = unsaved(&actor);
        let (messages, _) = sent(&rx);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, ids[..1]);
        assert_eq!(actor.session.current_id(), ids[0]);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].as_ref().unwrap().key, "event.save_failed");
        let view = actor.session.view();
        assert_eq!((view.saves, view.save_failure), (1, messages[0].clone()));
    }

    #[test]
    fn without_an_events_folder_nothing_is_saved() {
        let (mut actor, rx, ids, dir) = two_unsaved("save-nowhere");
        std::fs::remove_dir_all(&dir).unwrap();
        actor.cfg.events_dir = None;
        actor.on_command(EngineCommand::SaveEvents { ids: ids.to_vec() });
        assert_eq!(unsaved(&actor), ids);
        assert_eq!(sent(&rx).0, vec![says("event.no_events_dir")]);
        assert_eq!(
            actor.session.view().save_failure,
            says("event.no_events_dir")
        );
    }
}
