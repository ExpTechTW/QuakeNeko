//! The monitor startup driven by the settings store (docs/STATE.md, "Startup").
//!
//! The monitor's settings live in the store's `monitor` section. The desktop
//! shell validates and stores each `monitor_configure` before it forwards it
//! here, so the engine only reads the section: once, when it starts. It
//! configures the monitor with the stored settings and starts it when
//! `autostart` is set. A page that loads again sends nothing.

use super::Actor;

impl Actor {
    /// Configure the monitor with the stored settings, then start it when
    /// `autostart` is set. Once per engine, when it starts.
    pub(super) fn run_monitor_startup(&mut self) {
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
