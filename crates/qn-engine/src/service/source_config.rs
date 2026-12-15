//! Sources driven by the settings store (docs/STATE.md P9): the startup
//! step, Apply, and connecting or disconnecting one configured source.
//!
//! The configured list lives in [`crate::config::ConfigStore`]; the engine
//! reads it from [`crate::SharedState`] and never writes it, except to
//! record what it applied.

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use qn_store::StoreChange;

use crate::config::ConfigView;
use crate::shared::SharedState;
use crate::sources::{DataSourceConfig, active_signature, startup_sources};

use super::Actor;
use super::api::LinkPhase;
use super::link_phase_str;

/// How long the live engine waits for the page to import the `sources`
/// section before it connects the stored sources anyway (docs/STATE.md 3.4).
pub const SOURCE_STARTUP_TIMEOUT: Duration = Duration::from_secs(15);

/// The settings section the source startup waits for.
const SOURCES_SECTION: &str = "sources";

/// A startup step of the live engine (docs/STATE.md 3.4, step 6), armed and
/// waiting for the page to import one legacy settings section.
pub(super) struct SettingsWait {
    /// The section it waits for.
    section: &'static str,
    /// Run anyway from this instant on.
    deadline: Instant,
    /// Store changes since it was armed; one may be the section's import.
    changes: Receiver<StoreChange>,
    /// Ask the store again whether the section is imported.
    recheck: bool,
}

impl SettingsWait {
    /// True once `section` is imported or the wait is over.
    pub(super) fn due(&mut self, shared: &SharedState) -> bool {
        while self.changes.try_recv().is_ok() {
            self.recheck = true;
        }
        if Instant::now() >= self.deadline {
            return true;
        }
        if !self.recheck {
            return false;
        }
        self.recheck = false;
        match shared.config.legacy_imported(self.section) {
            Ok(imported) => imported,
            Err(err) => {
                log::warn!("{} startup: cannot read the settings ({err})", self.section);
                false
            }
        }
    }
}

impl Actor {
    /// A wait for `section` when the config asks this engine to run the
    /// startup steps: a live engine with the settings store. `None` for an
    /// offline engine, one without `shared`, or `source_startup: None`.
    pub(super) fn settings_wait(&self, section: &'static str) -> Option<SettingsWait> {
        let timeout = self.cfg.source_startup?;
        if self.cfg.offline {
            return None;
        }
        let shared = self.cfg.shared.as_ref()?;
        // Subscribe before the first check, so an import in between is seen.
        let changes = shared.config.subscribe();
        Some(SettingsWait {
            section,
            deadline: Instant::now() + timeout,
            changes,
            recheck: true,
        })
    }

    /// Arm the startup step when the config asks for it. Runs at once when
    /// the `sources` section was imported in an earlier session.
    pub(super) fn arm_source_startup(&mut self) {
        self.source_startup = self.settings_wait(SOURCES_SECTION);
        self.poll_source_startup();
    }

    /// Run the startup step once the `sources` section is imported or the
    /// wait is over. Cheap while it is not armed.
    pub(super) fn poll_source_startup(&mut self) {
        let due = match (self.source_startup.as_mut(), self.cfg.shared.as_ref()) {
            (Some(wait), Some(shared)) => wait.due(shared),
            _ => false,
        };
        if due {
            self.run_source_startup();
        }
    }

    /// Connect the configured startup sources (enabled and `auto_connect`)
    /// and record the configured list as applied. Once per engine.
    fn run_source_startup(&mut self) {
        self.source_startup = None;
        let Some((shared, view)) = self.configured_sources("the startup sources") else {
            return;
        };
        self.applied_sources = view.sources.clone();
        self.parked.clear();
        let startup = startup_sources(&view.sources);
        if !startup.is_empty() {
            self.connect_sources(startup, false);
            // Pinned channels the pins step already loaded: queued for the
            // discovery under way, or routed now (docs/STATE.md P10).
            self.route_pins();
        }
        self.record_applied(&shared, &view.sources);
    }

    /// The legacy source commands (`Connect`, `ConnectSources`,
    /// `ReconnectSources`, `Disconnect`) set the running set themselves: the
    /// startup step no longer runs and no `disconnected` entry is kept.
    pub(super) fn take_over_sources(&mut self) {
        self.source_startup = None;
        self.parked.clear();
    }

    /// `ApplySources`: connect every enabled configured source with a fresh
    /// `INFO STREAMS`, then record them as applied.
    pub(super) fn apply_sources(&mut self) {
        self.source_startup = None;
        let Some((shared, view)) = self.configured_sources("Apply") else {
            return;
        };
        self.parked.clear();
        self.applied_sources = view.sources.clone();
        self.connect_sources(view.sources.clone(), true);
        self.record_applied(&shared, &view.sources);
    }

    /// `ConnectSource{id}`: add one configured, enabled source to the
    /// running set. The others keep running as they are.
    pub(super) fn connect_source(&mut self, id: &str) {
        self.source_startup = None;
        if self.sources.iter().any(|s| s.config.id == id) {
            return;
        }
        let Some((_, view)) = self.configured_sources("the source") else {
            return;
        };
        let Some(config) = self.connection_config(&view.sources, id) else {
            self.problem(format!(
                "source {id:?} is not an enabled source in the settings"
            ));
            return;
        };
        self.parked.retain(|p| p.id != id);
        let list = self.running_with(&view.sources, vec![config]);
        self.connect_sources(list, false);
    }

    /// `ConnectAllSources`: add every configured, enabled source that is not
    /// running.
    pub(super) fn connect_all_sources(&mut self) {
        self.source_startup = None;
        let Some((_, view)) = self.configured_sources("the sources") else {
            return;
        };
        let added: Vec<DataSourceConfig> = view
            .sources
            .iter()
            .filter(|s| s.enabled && !self.sources.iter().any(|r| r.config.id == s.id))
            .filter_map(|s| self.connection_config(&view.sources, &s.id))
            .collect();
        if added.is_empty() {
            return;
        }
        self.parked
            .retain(|p| !added.iter().any(|source| source.id == p.id));
        let list = self.running_with(&view.sources, added);
        self.connect_sources(list, false);
    }

    /// `DisconnectSource{id}`: drop one source from the running set and keep
    /// its status listed as `disconnected`, so the page can still join it
    /// with its configuration by id.
    pub(super) fn disconnect_source(&mut self, id: &str) {
        self.source_startup = None;
        let Some(idx) = self.sources.iter().position(|s| s.config.id == id) else {
            return;
        };
        let mut parked = self.sources[idx].status_view(0);
        parked.phase = link_phase_str(LinkPhase::Disconnected).to_string();
        parked.detail.clear();
        parked.channels = 0;
        parked.streams.clear();
        parked.available_stations = 0;
        self.parked.retain(|p| p.id != id);
        self.parked.push(parked);
        let rest: Vec<DataSourceConfig> = self
            .sources
            .iter()
            .filter(|s| s.config.id != id)
            .map(|s| s.config.clone())
            .collect();
        self.connect_sources(rest, false);
    }

    /// The shared state and its settings view, or `None` after a problem
    /// naming `what` the engine could not connect.
    fn configured_sources(
        &mut self,
        what: &str,
    ) -> Option<(std::sync::Arc<SharedState>, ConfigView)> {
        let Some(shared) = self.cfg.shared.clone() else {
            self.problem(format!(
                "cannot connect {what}: this engine has no settings store"
            ));
            return None;
        };
        match shared.config.view() {
            Ok(view) => Some((shared, view)),
            Err(err) => {
                self.problem(format!("cannot connect {what}: settings: {err}"));
                None
            }
        }
    }

    /// What connecting `id` uses: its applied form when it was applied
    /// enabled (edits since then wait for Apply, docs/STATE.md D4), else its
    /// configured form. `None` unless `id` is configured and enabled.
    fn connection_config(
        &self,
        configured: &[DataSourceConfig],
        id: &str,
    ) -> Option<DataSourceConfig> {
        let current = configured.iter().find(|s| s.id == id && s.enabled)?;
        let applied = self
            .applied_sources
            .iter()
            .find(|s| s.id == id && s.enabled);
        Some(applied.unwrap_or(current).clone())
    }

    /// The running sources, as they run, plus `added`, in configured
    /// priority order. Running sources that are no longer configured keep
    /// running after the others, until the next Apply.
    fn running_with(
        &self,
        configured: &[DataSourceConfig],
        mut added: Vec<DataSourceConfig>,
    ) -> Vec<DataSourceConfig> {
        let mut running: Vec<DataSourceConfig> =
            self.sources.iter().map(|s| s.config.clone()).collect();
        let mut out = Vec::with_capacity(running.len() + added.len());
        for source in configured {
            if let Some(pos) = running.iter().position(|r| r.id == source.id) {
                out.push(running.remove(pos));
            } else if let Some(pos) = added.iter().position(|a| a.id == source.id) {
                out.push(added.remove(pos));
            }
        }
        out.extend(running);
        out.extend(added);
        out
    }

    fn record_applied(&mut self, shared: &SharedState, sources: &[DataSourceConfig]) {
        if let Err(err) = shared.config.record_applied(&active_signature(sources)) {
            self.problem(format!(
                "settings: cannot record the applied sources: {err}"
            ));
        }
    }
}
