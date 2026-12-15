//! Subscriptions kept in the settings store (docs/STATE.md P10).
//!
//! The live engine starts its pins (`extra_subscribed`) from
//! `subscriptions.pinned` once, after the page has imported the section or
//! the startup wait is over. Its `subscribe` pins the channels and its
//! `unsubscribe` unpins them, and discovery and the configured stream lists
//! leave the `unpinned` channels out, so a stream turned off by hand stays
//! off after a reconnect or a restart (D8).
//!
//! An offline engine (a manual window), or one showing loaded files, never
//! reads or writes the section: removing a station there edits the loaded
//! dataset only (D9).

use std::collections::BTreeSet;
use std::sync::Arc;

use qn_core::Nslc;

use crate::config::{nslc_from_text, nslc_text};
use crate::shared::SharedState;

use super::Actor;

/// The settings section the pins step waits for.
const SUBSCRIPTIONS_SECTION: &str = "subscriptions";

impl Actor {
    /// The settings store when this engine keeps its subscriptions there: a
    /// live engine with `shared`, not showing loaded files.
    fn subscription_settings(&self) -> Option<Arc<SharedState>> {
        if self.cfg.offline || self.offline_mode {
            return None;
        }
        self.cfg.shared.clone()
    }

    /// Arm the pins step with the source startup's wait. Runs at once when
    /// the `subscriptions` section was imported in an earlier session.
    pub(super) fn arm_pins_startup(&mut self) {
        self.pins_startup = self.settings_wait(SUBSCRIPTIONS_SECTION);
        self.poll_pins_startup();
    }

    /// Run the pins step once the `subscriptions` section is imported or the
    /// wait is over. Cheap while it is not armed.
    pub(super) fn poll_pins_startup(&mut self) {
        let due = match (self.pins_startup.as_mut(), self.cfg.shared.as_ref()) {
            (Some(wait), Some(shared)) => wait.due(shared),
            _ => false,
        };
        if due {
            self.run_pins_startup();
        }
    }

    /// Add the stored pins to the running subscriptions. Once per engine: a
    /// page that loads again sends nothing (docs/STATE.md D7).
    fn run_pins_startup(&mut self) {
        self.pins_startup = None;
        let Some(shared) = self.cfg.shared.clone() else {
            return;
        };
        let pinned = match shared.config.subscriptions() {
            Ok(section) => section.pinned,
            Err(err) => {
                self.problem(format!("settings: cannot read the pinned channels: {err}"));
                return;
            }
        };
        let pins: Vec<Nslc> = pinned.iter().filter_map(|n| nslc_from_text(n)).collect();
        if !pins.is_empty() {
            self.route_subscriptions(pins);
        }
    }

    /// Route the pins again after the running set changed: each is queued
    /// for a discovery under way, or given to the source that serves it.
    pub(super) fn route_pins(&mut self) {
        if !self.extra_subscribed.is_empty() {
            let pins = self.extra_subscribed.clone();
            self.route_subscriptions(pins);
        }
    }

    /// Pin (`pin`) or unpin `nslcs` in the settings, on a live engine only.
    pub(super) fn persist_subscriptions(&mut self, nslcs: &[Nslc], pin: bool) {
        let Some(shared) = self.subscription_settings() else {
            return;
        };
        let texts: Vec<String> = nslcs.iter().map(nslc_text).collect();
        let result = if pin {
            shared.config.pin(&texts)
        } else {
            shared.config.unpin(&texts)
        };
        if let Err(err) = result {
            let what = if pin { "pin" } else { "unpin" };
            self.problem(format!("settings: cannot {what} the channels: {err}"));
        }
    }

    /// The channels turned off by hand (`subscriptions.unpinned`), in their
    /// stored form. Empty on an engine that does not keep its subscriptions
    /// in the settings.
    pub(super) fn unpinned_channels(&self) -> BTreeSet<String> {
        let Some(shared) = self.subscription_settings() else {
            return BTreeSet::new();
        };
        match shared.config.subscriptions() {
            Ok(section) => section.unpinned.into_iter().collect(),
            Err(err) => {
                log::warn!("subscriptions: cannot read the unpinned channels ({err})");
                BTreeSet::new()
            }
        }
    }
}

/// Drop the `unpinned` channels from `streams`. True when it held streams
/// and every one of them was unpinned: the source then has nothing to
/// stream because the user turned it all off, not because nothing was found.
pub(super) fn drop_unpinned(streams: &mut Vec<Nslc>, unpinned: &BTreeSet<String>) -> bool {
    if unpinned.is_empty() || streams.is_empty() {
        return false;
    }
    streams.retain(|n| !unpinned.contains(&nslc_text(n)));
    streams.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_unpinned_matches_the_stored_form() {
        let nacb = Nslc::new("TW", "NACB", "", "BHZ");
        let tato = Nslc::new("IU", "TATO", "00", "BHZ");
        let unpinned: BTreeSet<String> = ["TW.NACB.--.BHZ".to_string()].into();
        let mut streams = vec![nacb.clone(), tato.clone()];
        assert!(!drop_unpinned(&mut streams, &unpinned));
        assert_eq!(streams, vec![tato.clone()]);

        let mut only = vec![nacb.clone()];
        assert!(drop_unpinned(&mut only, &unpinned), "all turned off");
        assert!(only.is_empty());

        let mut none: Vec<Nslc> = Vec::new();
        assert!(!drop_unpinned(&mut none, &unpinned), "nothing was found");
        let mut kept = vec![nacb];
        assert!(!drop_unpinned(&mut kept, &BTreeSet::new()));
        assert_eq!(kept.len(), 1);
    }
}
