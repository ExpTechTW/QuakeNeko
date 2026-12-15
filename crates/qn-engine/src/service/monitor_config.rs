//! The monitor startup driven by the settings store (docs/STATE.md P11).
//!
//! The monitor's settings live in the store's `monitor` section. The desktop
//! shell validates and stores each `monitor_configure` before it forwards it
//! here, so the engine only reads the section: once, at startup, after the
//! page has imported it or the startup wait is over. It configures the
//! monitor with the stored settings and starts it when `autostart` is set.
//! A page that loads again sends nothing (D7).

use super::Actor;

/// The settings section the monitor startup waits for.
const MONITOR_SECTION: &str = "monitor";

impl Actor {
    /// Arm the monitor startup with the source startup's wait. Runs at once
    /// when the `monitor` section was imported in an earlier session.
    pub(super) fn arm_monitor_startup(&mut self) {
        self.monitor_startup = self.settings_wait(MONITOR_SECTION);
        self.poll_monitor_startup();
    }

    /// Run the monitor startup once the `monitor` section is imported or the
    /// wait is over. Cheap while it is not armed.
    pub(super) fn poll_monitor_startup(&mut self) {
        let due = match (self.monitor_startup.as_mut(), self.cfg.shared.as_ref()) {
            (Some(wait), Some(shared)) => wait.due(shared),
            _ => false,
        };
        if due {
            self.run_monitor_startup();
        }
    }

    /// A start, stop or replay sent before the startup ran: the user took
    /// over, so the startup no longer runs. A `monitor_configure` does not
    /// cancel it; the store already holds what it carries.
    pub(super) fn take_over_monitor(&mut self) {
        self.monitor_startup = None;
    }

    /// Configure the monitor with the stored settings, then start it when
    /// `autostart` is set. Once per engine.
    fn run_monitor_startup(&mut self) {
        self.monitor_startup = None;
        let Some(shared) = self.cfg.shared.clone() else {
            return;
        };
        let settings = match shared.config.view() {
            Ok(view) => view.monitor,
            Err(err) => {
                self.problem(format!("settings: cannot read the monitor settings: {err}"));
                return;
            }
        };
        // A start must not run on settings the monitor refuses. The store
        // only holds valid ones, so this is a guard.
        if let Err(err) = settings.validate() {
            self.problem(format!("stored monitor settings refused: {err}"));
            return;
        }
        let autostart = settings.autostart;
        self.monitor_configure(settings);
        if autostart {
            self.monitor_start();
        }
    }
}
