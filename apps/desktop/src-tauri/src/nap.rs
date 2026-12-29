//! Keeps macOS App Nap from throttling the auto monitor's cycles and the
//! tsunami simulations.
//!
//! While the live monitor (not a replay) or a simulation runs, the shell
//! holds an `NSProcessInfo` activity begun with
//! `NSActivityUserInitiatedAllowingIdleSystemSleep`: the app is not napped,
//! but the Mac may still go to sleep when idle. The activity ends when both
//! have stopped. Elsewhere this is a no-op.

use qn_engine::{MonitorState, MonitorView, TsunamiState, TsunamiView};

/// Whether `view` calls for the activity: the live monitor is running.
pub(crate) fn wants_activity(view: &MonitorView) -> bool {
    view.state != MonitorState::Stopped && view.replay.is_none()
}

/// Whether `view` calls for the activity: a simulation goes on or waits.
pub(crate) fn simulates(view: &TsunamiView) -> bool {
    view.runs
        .iter()
        .any(|run| matches!(run.state, TsunamiState::Queued | TsunamiState::Running))
}

/// Holds the activity between [`AppNap::hold`]`(true)` and `hold(false)`
/// (or drop). Lives on the thread that forwards engine notices.
#[derive(Default)]
pub(crate) struct AppNap {
    #[cfg(target_os = "macos")]
    activity: Option<
        objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2::runtime::NSObjectProtocol>>,
    >,
    #[cfg(not(target_os = "macos"))]
    held: bool,
}

impl AppNap {
    /// Begins (`true`) or ends (`false`) the activity. Repeating a state does
    /// nothing.
    pub(crate) fn hold(&mut self, on: bool) {
        if on == self.is_held() {
            return;
        }
        #[cfg(target_os = "macos")]
        {
            use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
            let info = NSProcessInfo::processInfo();
            match (on, self.activity.take()) {
                (true, None) => {
                    let reason = NSString::from_str("QuakeNeko monitor or simulation");
                    self.activity = Some(info.beginActivityWithOptions_reason(
                        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                        &reason,
                    ));
                }
                (true, Some(activity)) => self.activity = Some(activity),
                (false, Some(activity)) => {
                    // SAFETY: `activity` is the token `beginActivityWithOptions:reason:`
                    // returned, ended exactly once.
                    unsafe { info.endActivity(&activity) };
                }
                (false, None) => {}
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.held = on;
        }
    }

    /// Whether the activity is held.
    pub(crate) fn is_held(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.activity.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.held
        }
    }
}

impl Drop for AppNap {
    fn drop(&mut self) {
        self.hold(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qn_engine::ReplayView;

    fn view(state: MonitorState, replay: bool) -> MonitorView {
        MonitorView {
            state,
            busy: false,
            stations_live: 0,
            stations_total: 0,
            last_cycle_at: None,
            cycle_ms: None,
            lag_s: None,
            picks_10m: 0,
            events_today: 0,
            error: None,
            replay: replay.then_some(ReplayView {
                t0: 0.0,
                t1: 1.0,
                now: 0.0,
            }),
            teleseisms: Vec::new(),
        }
    }

    #[test]
    fn only_the_live_monitor_holds_the_activity() {
        assert!(!wants_activity(&view(MonitorState::Stopped, false)));
        assert!(wants_activity(&view(MonitorState::Running, false)));
        assert!(wants_activity(&view(MonitorState::NoData, false)));
        assert!(wants_activity(&view(MonitorState::Error, false)));
        assert!(!wants_activity(&view(MonitorState::Running, true)));
    }

    #[test]
    fn a_simulation_holds_the_activity_until_it_is_over() {
        use qn_engine::{TsunamiDataState, TsunamiDataView, TsunamiEtaOf, TsunamiRunView};
        let with = |states: &[TsunamiState]| {
            let run = |&state| TsunamiRunView {
                id: 1,
                state,
                error: None,
                name: None,
                model: serde_json::from_value("comcot".into()).unwrap(),
                stage: None,
                done: 0,
                total: 0,
                simulated_s: 0.0,
                elapsed_s: 0.0,
                eta_s: None,
                eta_of: TsunamiEtaOf::Run,
                frame: 0,
            };
            simulates(&TsunamiView {
                runs: states.iter().map(run).collect(),
                data: TsunamiDataView {
                    state: TsunamiDataState::Ready,
                    done: 0,
                    total: 0,
                    error: None,
                },
            })
        };
        use TsunamiState::{Cancelled, Done, Failed, Queued, Running};
        assert!(!with(&[]));
        assert!(!with(&[Done, Cancelled, Failed]));
        assert!(with(&[Done, Queued]));
        assert!(with(&[Running]));
    }

    #[test]
    fn hold_begins_and_ends_once() {
        let mut nap = AppNap::default();
        assert!(!nap.is_held());
        nap.hold(true);
        assert!(nap.is_held());
        nap.hold(true);
        assert!(nap.is_held());
        nap.hold(false);
        assert!(!nap.is_held());
        nap.hold(false);
        assert!(!nap.is_held());
        nap.hold(true);
        drop(nap);
    }
}
