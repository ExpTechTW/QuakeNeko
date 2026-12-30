//! The live shell and the manual-window shells, routed by window label.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use qn_engine::backup::{BackupCommand, BackupReply, BackupTokens};
use qn_engine::{EngineCommand, SharedState, TsunamiPrefill, TsunamiRequest};
use serde_json::{Value, json};

use crate::commands::backup::Dialogs;
use crate::commands::config::MAIN_WINDOW;
use crate::intents::{EventCommand, MonitorCommand};
use crate::leave::{Leave, Leaving};
use crate::lock;
use crate::modes::Mode;
use crate::notice::{
    HELICORDER_VIEWPORT, LIVE_OWNED, is_helicorder_window, publish_config, publish_notice,
    publish_responses, spawn_forwarder, spawn_shared_forwarder,
};
use crate::shell::Shell;

/// The log window's label: it has no engine of its own.
pub(crate) const LOG_WINDOW: &str = "log";
/// The label of the one window of the tsunami simulations, which are the live
/// engine's.
pub(crate) const TSUNAMI_WINDOW: &str = "tsunami";

/// Manages the live streaming shell (`main` window) alongside any number of
/// independent offline manual windows (`manual-<n>`), so real-time monitoring
/// stays running in the background while analyzing files.
pub(crate) struct ShellHub {
    /// This hub, for the shells it lists ([`Shell::hub`]).
    me: Weak<ShellHub>,
    pub(crate) live: Arc<Shell>,
    /// The store, settings and clock every shell shares: the live shell's.
    pub(crate) shared: Arc<SharedState>,
    /// The settings file a backup preview read, kept for `apply` under its
    /// token (docs/STATE.md, "Backup"): one at a time, for ten minutes.
    pub(crate) backups: BackupTokens,
    files: Mutex<HashMap<String, Arc<Shell>>>,
    /// The window whose engine each child window uses: `main` or
    /// `manual-<m>`, by the label of the helicorder (`helicorder-<n>`),
    /// analysis (`analysis-<n>`) or tsunami window.
    owners: Mutex<HashMap<String, String>>,
    /// The quit or restart that waits for desks with unsaved changes.
    leaving: Mutex<Option<Leaving>>,
    /// Cache directory (FDSN / global catalog caches).
    data_dir: Option<PathBuf>,
    events_dir: Option<PathBuf>,
    next_file: AtomicU64,
    next_heli: AtomicU64,
    next_analysis: AtomicU64,
}

impl ShellHub {
    /// The hub around `live`, whose shared state every manual shell gets too.
    /// Starts the `qn-shared` thread, which publishes the settings view and
    /// the responses summary into every shell, now and after each change,
    /// and sends `RefreshResponses` to every engine when the response epochs
    /// change (docs/STATE.md, "Responses").
    pub(crate) fn new(
        live: Arc<Shell>,
        data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Arc<Self> {
        let shared = Arc::clone(&live.shared);
        let hub = Arc::new_cyclic(|me: &Weak<Self>| {
            *lock(&live.hub) = me.clone();
            Self {
                me: me.clone(),
                live,
                shared,
                backups: BackupTokens::new(),
                files: Mutex::new(HashMap::new()),
                owners: Mutex::new(HashMap::new()),
                leaving: Mutex::new(None),
                data_dir,
                events_dir,
                next_file: AtomicU64::new(1),
                next_heli: AtomicU64::new(1),
                next_analysis: AtomicU64::new(1),
            }
        });
        let weak = Arc::downgrade(&hub);
        spawn_shared_forwarder(&hub.shared, move || weak.upgrade().map(|hub| hub.shells()));
        hub
    }

    /// The live shell and every manual one.
    pub(crate) fn shells(&self) -> Vec<Arc<Shell>> {
        let mut shells = vec![Arc::clone(&self.live)];
        shells.extend(lock(&self.files).values().cloned());
        shells
    }

    /// The window and shell of every engine, the live one first.
    pub(crate) fn engines(&self) -> Vec<(String, Arc<Shell>)> {
        let mut engines: Vec<(String, Arc<Shell>)> = lock(&self.files)
            .iter()
            .map(|(label, shell)| (label.clone(), Arc::clone(shell)))
            .collect();
        // `manual-<n>` by its number.
        engines.sort_by_key(|(label, _)| (label.len(), label.clone()));
        engines.insert(0, (MAIN_WINDOW.to_string(), Arc::clone(&self.live)));
        engines
    }

    /// Publishes `notice` into every shell, retained. The list stays locked
    /// meanwhile, so a shell being added ([`Self::create_manual_shell`])
    /// gets either this notice or the live shell's retained one, never the
    /// older one last.
    pub(crate) fn publish_everywhere(&self, notice: &Arc<Value>) {
        let files = lock(&self.files);
        for shell in std::iter::once(&self.live).chain(files.values()) {
            publish_notice(shell, Arc::clone(notice));
        }
    }

    /// The global station catalogue has loaded: every engine fills its
    /// stations from it, the manual ones included (docs/STATE.md, "Station metadata").
    pub(crate) fn global_catalog_ready(&self) {
        for shell in self.shells() {
            let _ = shell.send(EngineCommand::ApplyGlobalCatalog);
        }
    }

    /// The window whose engine window `label` uses: a child window's owner,
    /// else `label` itself.
    fn owner_for(&self, label: &str) -> String {
        let owner = lock(&self.owners).get(label).cloned();
        owner.unwrap_or_else(|| label.to_string())
    }

    /// The label for a new child window of the window `caller` belongs to,
    /// and that owner's label.
    fn register_child(
        &self,
        kind: &str,
        next: &AtomicU64,
        caller: &str,
    ) -> Result<(String, String), String> {
        let owner = self.owner_for(caller);
        let _ = self.shell_for(&owner)?;
        let label = format!("{kind}-{}", next.fetch_add(1, Ordering::SeqCst));
        lock(&self.owners).insert(label.clone(), owner.clone());
        Ok((label, owner))
    }

    pub(crate) fn register_helicorder(&self, caller: &str) -> Result<(String, String), String> {
        self.register_child(HELICORDER_VIEWPORT, &self.next_heli, caller)
    }

    pub(crate) fn register_analysis(&self, caller: &str) -> Result<(String, String), String> {
        self.register_child("analysis", &self.next_analysis, caller)
    }

    /// The tsunami window opens: it uses the live engine. False when it is
    /// open or another call is opening it: whoever gets true makes the window,
    /// and says [`Self::window_closed`] when that fails.
    pub(crate) fn register_tsunami(&self) -> bool {
        lock(&self.owners)
            .insert(TSUNAMI_WINDOW.into(), MAIN_WINDOW.into())
            .is_none()
    }

    /// The request of a simulation filled in from the event `prefill` names:
    /// the open one of window `caller`, or the live monitor's.
    pub(crate) fn tsunami_request(
        &self,
        caller: &str,
        prefill: TsunamiPrefill,
    ) -> Result<TsunamiRequest, String> {
        let shell = match prefill {
            TsunamiPrefill::Open => self.shell_for(caller)?,
            TsunamiPrefill::Auto { .. } => self.live_for(caller)?,
        };
        shell.engine.tsunami_request(prefill)
    }

    /// The log window or a child window closed, or could not open: its page
    /// gets no more frames and notices, a helicorder window's viewport goes
    /// with it, and the tsunami window's simulations end and are forgotten.
    /// The viewport only for that one: the engine answers a command once it is
    /// free, and this runs on the UI thread, so closing any other window
    /// must not wait for a file being loaded or a channel being analysed.
    pub(crate) fn window_closed(&self, label: &str) {
        if let Ok(shell) = self.notice_shell_for(label) {
            shell.unsubscribe_window(label);
            if is_helicorder_window(label) {
                let _ = shell.remove_viewport(label.to_string());
            }
            if label == TSUNAMI_WINDOW {
                shell.engine.tsunami().close_all();
            }
        }
        lock(&self.owners).remove(label);
    }

    /// Forgets the child windows of `owner`, and returns their labels.
    pub(crate) fn take_children(&self, owner: &str) -> Vec<String> {
        lock(&self.owners)
            .extract_if(|_, of| of == owner)
            .map(|(child, _)| child)
            .collect()
    }

    pub(crate) fn shell_for(&self, label: &str) -> Result<Arc<Shell>, String> {
        let owner = self.owner_for(label);
        if owner == "main" || owner == HELICORDER_VIEWPORT {
            return Ok(Arc::clone(&self.live));
        }
        lock(&self.files)
            .get(&owner)
            .cloned()
            .ok_or_else(|| format!("unknown window {label}"))
    }

    /// The shell whose notices window `label` gets: its own, except the log
    /// window's, which has no engine and follows the live shell for the
    /// settings it draws with (`general`: theme and language).
    pub(crate) fn notice_shell_for(&self, label: &str) -> Result<Arc<Shell>, String> {
        if label == LOG_WINDOW {
            Ok(Arc::clone(&self.live))
        } else {
            self.shell_for(label)
        }
    }

    /// The live shell, for a command from window `caller` that changes
    /// app-wide state: the auto monitor, the tsunami simulations. It reaches
    /// the live engine whichever window sends it (docs/STATE.md, "The shell
    /// hub"); a manual window's engine is offline.
    /// `caller` must still be a known window. Sources and the NTP server are
    /// settings, which `config_command` sends to the live engine.
    pub(crate) fn live_for(&self, caller: &str) -> Result<Arc<Shell>, String> {
        let _ = self.shell_for(caller)?;
        Ok(Arc::clone(&self.live))
    }

    /// The monitor's settings are validated and stored before the live
    /// engine gets them (see [`crate::commands::monitor::run`]).
    /// `monitor_replay` stays bridge-only: the windowed app gets an error.
    pub(crate) fn monitor_command(&self, caller: &str, cmd: MonitorCommand) -> Result<(), String> {
        let live = self.live_for(caller)?;
        crate::commands::monitor::run(&live, cmd, false)
    }

    /// An event command, in window `caller`'s engine (see
    /// [`Self::event_shell_for`]).
    pub(crate) fn event_command(&self, caller: &str, cmd: EventCommand) -> Result<(), String> {
        self.event_shell_for(caller, &cmd)?.event_command(cmd)
    }

    /// The shell an event command from window `caller` goes to: the
    /// window's own, except a catalogue refresh, which goes to the live
    /// engine, the owner of the catalogue every window shows
    /// (docs/STATE.md, "The earthquake catalogue").
    pub(crate) fn event_shell_for(
        &self,
        caller: &str,
        cmd: &EventCommand,
    ) -> Result<Arc<Shell>, String> {
        if matches!(cmd, EventCommand::RefreshCatalog) {
            self.live_for(caller)
        } else {
            self.shell_for(caller)
        }
    }

    /// `backup_command` from window `caller`, over the shared store: an
    /// import from any window reaches every window through the store's
    /// change (see [`crate::commands::backup::run`]). `caller` must be a
    /// known window.
    ///
    /// An import that wrote `workspace` also sends every window the view:
    /// a commit of only `workspace` sends no `config` notice
    /// ([`crate::notice::sends_config`]), and the main window learns from
    /// the view's `section_revisions.workspace` that its layout was
    /// replaced, so it loads it again instead of saving the old one over it
    /// (docs/STATE.md, "The main window's layout").
    pub(crate) fn backup(
        &self,
        caller: &str,
        cmd: BackupCommand,
        dialogs: &dyn Dialogs,
    ) -> Result<BackupReply, String> {
        let _ = self.shell_for(caller)?;
        let reply = crate::commands::backup::run(&self.shared, &self.backups, cmd, dialogs)?;
        if let BackupReply::Applied { sections, .. } = &reply
            && sections.iter().any(|s| s.section == "workspace")
        {
            publish_config(&self.shells());
        }
        Ok(reply)
    }

    pub(crate) fn create_manual_shell(&self) -> Result<(String, Arc<Shell>), String> {
        let seq = self.next_file.fetch_add(1, Ordering::SeqCst);
        let label = format!("manual-{seq}");
        let shell = Arc::new(Shell::start(
            Mode::Manual,
            Arc::clone(&self.shared),
            self.data_dir.clone(),
            self.events_dir.clone(),
        )?);
        *lock(&shell.hub) = self.me.clone();
        // Listed first, so a change from now on reaches it through the
        // `qn-shared` thread, and an app-wide notice of any engine through
        // the hub. The forwarder starts only then: its engine's first
        // `saved_events` goes to the listed shells, and would miss this one.
        // Last the current view and responses summary, for its page, and
        // what the live engine owns.
        lock(&self.files).insert(label.clone(), Arc::clone(&shell));
        spawn_forwarder(&shell);
        publish_config(std::slice::from_ref(&shell));
        publish_responses(std::slice::from_ref(&shell));
        // Under the list's lock (see `publish_everywhere`).
        let _files = lock(&self.files);
        for notice in LIVE_OWNED
            .iter()
            .filter_map(|k| self.live.retained_notice(k))
        {
            publish_notice(&shell, notice);
        }
        Ok((label, shell))
    }

    /// Every manual window open now, with whether its workspace has unsaved
    /// changes, asked of its engine (fail-closed: no answer in time means
    /// dirty), for [`crate::review::choose_desk`].
    pub(crate) fn manual_desks(&self) -> Vec<(String, bool)> {
        self.manual_labels()
            .into_iter()
            .map(|label| {
                let dirty = self
                    .shell_for(&label)
                    .is_ok_and(|shell| shell.engine.workspace_dirty().unwrap_or(true));
                (label, dirty)
            })
            .collect()
    }

    /// The labels of every manual window open now.
    fn manual_labels(&self) -> Vec<String> {
        lock(&self.files).keys().cloned().collect()
    }

    /// Asks the desk `label` about its unsaved changes, or the tsunami window
    /// about its unfinished simulations, before it closes; false when it has
    /// none, or no page that can answer ([`Shell::ask`]).
    /// The dirty question goes to the desk's engine, fail-closed on timeout.
    pub(crate) fn ask_desk(&self, label: &str) -> bool {
        let loses = if label == TSUNAMI_WINDOW {
            self.live.engine.tsunami().is_busy()
        } else {
            self.shell_for(label)
                .is_ok_and(|shell| shell.engine.workspace_dirty().unwrap_or(true))
        };
        loses
            && self
                .shell_for(label)
                .is_ok_and(|shell| shell.ask(label, &json!({ "type": "close_requested" })))
    }

    /// Asks every desk with unsaved changes, and the tsunami window with
    /// unfinished simulations, before `what`, which waits for them
    /// ([`Self::answered`]). Returns the desks asked; none, and nothing waits.
    pub(crate) fn ask_before(&self, what: Leave) -> Vec<String> {
        // Held while asking, so no answer comes before the list is there.
        let mut leaving = lock(&self.leaving);
        let mut asked: Vec<String> = self.manual_labels().into_iter().collect();
        asked.push(TSUNAMI_WINDOW.into());
        asked.retain(|label| self.ask_desk(label));
        asked.sort();
        *leaving = (!asked.is_empty()).then(|| Leaving {
            what,
            asked: asked.clone(),
        });
        asked
    }

    /// The desk `label` closed: what waited for it alone may go on.
    pub(crate) fn answered(&self, label: &str) -> Option<Leave> {
        let mut leaving = lock(&self.leaving);
        let waiting = leaving.as_mut()?;
        waiting.asked.retain(|l| l != label);
        if !waiting.asked.is_empty() {
            return None;
        }
        leaving.take().map(|done| done.what)
    }

    /// A desk stays open, so nothing quits or restarts.
    pub(crate) fn stay(&self) {
        *lock(&self.leaving) = None;
    }

    pub(crate) fn remove_file_shell(&self, label: &str) {
        let removed = lock(&self.files).remove(label);
        if let Some(shell) = removed {
            shell.shutdown();
        }
    }

    pub(crate) fn shutdown_all(&self) {
        let files: Vec<Arc<Shell>> = lock(&self.files).drain().map(|(_, s)| s).collect();
        for shell in files {
            shell.shutdown();
        }
        self.live.shutdown();
        self.shared.stop_clock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;
    use std::thread;
    use std::time::{Duration, Instant};

    use crate::shell::PAGE_PATIENCE;
    use qn_core::{Nslc, Phase};
    use qn_engine::config::ViewPart;
    use qn_engine::{
        ClockSpec, ConfigCommand, ConfigStore, ConfigView, DataSourceConfig, EngineCommand,
        LinkPhase, MonitorSettings, Store,
    };
    use serde_json::{Value, json};
    use std::sync::mpsc;

    use crate::commands::config::run;
    use crate::notice::tests::{NtpProbe, page_channel, shell_on, shell_with, smoke_shared};
    use crate::notice::{
        config_notice, ntp_json, pause_forwarder_for_test, publish_notice,
        resume_forwarder_for_test,
    };
    use crate::test_support::temp_dir;

    #[test]
    fn shell_hub_isolates_live_and_file_windows() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None);
        assert!(Arc::ptr_eq(&hub.shell_for("main").unwrap(), &hub.live));
        assert!(hub.shell_for("manual-99").is_err());

        let (label1, file1) = hub.create_manual_shell().expect("manual 1 starts");
        let (label2, file2) = hub.create_manual_shell().expect("manual 2 starts");
        assert_eq!(label1, "manual-1");
        assert_eq!(label2, "manual-2");
        assert!(Arc::ptr_eq(&hub.shell_for("manual-1").unwrap(), &file1));
        assert!(Arc::ptr_eq(&hub.shell_for("manual-2").unwrap(), &file2));
        assert!(!Arc::ptr_eq(&file1, &hub.live));
        assert!(!Arc::ptr_eq(&file1, &file2));

        // Closing one manual window leaves main and other manual windows untouched.
        hub.remove_file_shell("manual-1");
        assert!(hub.shell_for("manual-1").is_err());
        assert!(hub.shell_for("manual-2").is_ok());
        assert!(hub.shell_for("main").is_ok());

        hub.shutdown_all();
    }

    /// A desk with unsaved changes is asked before it closes and before the
    /// app quits, which goes on once every desk asked has closed, or not at
    /// all when one stays. A saved desk, and one whose page cannot answer,
    /// is not waited for.
    #[test]
    fn unsaved_desks_are_asked_before_leaving() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None);
        let mut pages = Vec::new();
        for _ in 0..3 {
            let (label, shell) = hub.create_manual_shell().expect("manual starts");
            let (page, rx) = page_channel();
            lock(&shell.notices).insert(label.clone(), page);
            pages.push((label, shell, rx));
        }
        let questions = |rx: &mpsc::Receiver<Value>| {
            rx.try_iter()
                .filter(|n| n["type"] == "close_requested")
                .count()
        };
        let edit = |shell: &Shell| {
            assert_eq!(shell.engine.send(EngineCommand::NewEvent), Ok(()));
            assert_eq!(
                shell.engine.send(EngineCommand::PlacePick {
                    nslc: Nslc::new("TW", "NACB", "", "BHZ"),
                    phase: Phase::P,
                    time: 1.7e9 - 1000.0,
                }),
                Ok(())
            );
        };
        assert!(!hub.ask_desk(&pages[0].0), "nothing to save");
        assert!(hub.ask_before(Leave::Quit).is_empty());
        assert_eq!(*lock(&hub.leaving), None);

        edit(&pages[0].1);
        edit(&pages[1].1);
        assert!(hub.ask_desk(&pages[0].0));
        assert_eq!(questions(&pages[0].2), 1);
        assert_eq!(hub.answered(&pages[0].0), None, "only that desk closes");

        let both = [pages[0].0.clone(), pages[1].0.clone()];
        assert_eq!(hub.ask_before(Leave::Restart), both);
        let asked: Vec<usize> = pages.iter().map(|(_, _, rx)| questions(rx)).collect();
        assert_eq!(asked, [1, 1, 0]);
        assert_eq!(hub.answered(&pages[2].0), None);
        assert_eq!(hub.answered(&both[0]), None);
        assert_eq!(hub.answered(&both[1]), Some(Leave::Restart));
        assert_eq!(hub.answered(&both[1]), None);
        // The third was edited meanwhile: asked again, it is not lost.
        edit(&pages[2].1);
        assert!(hub.ask_before(Leave::Restart).contains(&pages[2].0));
        hub.stay();
        // Clear the third desk's workspace: it is clean again.
        assert_eq!(
            pages[2].1.engine.send(EngineCommand::ClearWorkspace),
            Ok(())
        );
        assert_eq!(hub.ask_before(Leave::Restart), both);

        // One stays: nothing goes on when the other closes.
        assert_eq!(hub.ask_before(Leave::Quit).len(), 2);
        hub.stay();
        assert_eq!(hub.answered(&both[0]), None);
        assert_eq!(hub.answered(&both[1]), None);

        // A page that took no question for a while will not take this one,
        // until it says so or starts again.
        let long_ago = Instant::now().checked_sub(PAGE_PATIENCE * 2).unwrap();
        let hung = || lock(&pages[0].1.unheard).insert(both[0].clone(), long_ago);
        hung();
        assert!(!hub.ask_desk(&both[0]));
        assert_eq!(hub.ask_before(Leave::Quit), both[1..]);
        pages[0].1.heard(&both[0]);
        assert!(hub.ask_desk(&both[0]));
        hung();
        let (page, _rx) = page_channel();
        pages[0].1.subscribe_events(&both[0], page).unwrap();
        assert!(hub.ask_desk(&both[0]));

        // Without a page there is nobody to ask.
        lock(&pages[0].1.notices).clear();
        assert!(!hub.ask_desk(&both[0]));
        assert_eq!(hub.ask_before(Leave::Quit), both[1..]);
    }

    /// The tsunami window uses the live engine. It is asked like a desk while
    /// a simulation goes on or waits, and takes them with it.
    #[test]
    fn unfinished_simulations_are_asked_about_and_end_with_their_window() {
        let hub = smoke_hub();
        assert!(hub.shell_for(TSUNAMI_WINDOW).is_err());
        assert!(hub.register_tsunami());
        assert!(!hub.register_tsunami(), "a second click makes no window");
        assert!(Arc::ptr_eq(
            &hub.shell_for(TSUNAMI_WINDOW).unwrap(),
            &hub.live
        ));
        let (page, rx) = page_channel();
        lock(&hub.live.notices).insert(TSUNAMI_WINDOW.into(), page);
        assert!(!hub.ask_desk(TSUNAMI_WINDOW), "nothing runs");
        assert!(hub.ask_before(Leave::Quit).is_empty());

        // Far more than ends before the questions below.
        let request: TsunamiRequest = serde_json::from_value(json!({
            "source": {"lat": {"value": 38.0}, "lon": {"value": 143.0}, "mw": {"value": 8.0}},
            "run": {"hours": {"value": 24.0}},
        }))
        .expect("a request");
        let tsunami = hub.live.engine.tsunami();
        for _ in 0..50 {
            tsunami.start(request.clone()).expect("queued");
        }
        assert!(hub.ask_desk(TSUNAMI_WINDOW));
        assert_eq!(hub.ask_before(Leave::Quit), [TSUNAMI_WINDOW]);
        let questions = rx.try_iter().filter(|n| n["type"] == "close_requested");
        assert_eq!(questions.count(), 2);

        hub.window_closed(TSUNAMI_WINDOW);
        assert_eq!(hub.answered(TSUNAMI_WINDOW), Some(Leave::Quit));
        assert!(!tsunami.is_busy() && tsunami.view().runs.is_empty());
        assert!(hub.shell_for(TSUNAMI_WINDOW).is_err());
        assert!(hub.register_tsunami(), "it can be opened again");
        hub.shutdown_all();
    }

    /// `open` reads the event of the calling window, `auto` the live monitor's
    /// whichever window asks.
    #[test]
    fn a_simulation_is_filled_in_from_the_calling_windows_event() {
        let hub = smoke_hub();
        let (desk, _shell) = hub.create_manual_shell().expect("manual starts");
        let auto = || TsunamiPrefill::Auto { id: "x".into() };
        for caller in ["main", &desk] {
            let open = hub.tsunami_request(caller, TsunamiPrefill::Open);
            assert_eq!(open, Err("no_location".into()));
            let other = hub.tsunami_request(caller, auto());
            assert_eq!(other, Err("unknown_event".into()));
        }
        assert!(hub.tsunami_request("manual-9", auto()).is_err());
        hub.shutdown_all();
    }

    /// While the forwarder is paused, a real edit stays out of the retained
    /// notices; once disarmed, the edit reaches the retained notices. The
    /// desk is not asked here because no page can answer.
    #[test]
    fn paused_forwarder_keeps_an_edit_out_of_the_retained_notices() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None);
        let (label, shell) = hub.create_manual_shell().expect("manual starts");
        pause_forwarder_for_test(&shell);
        assert_eq!(shell.engine.send(EngineCommand::NewEvent), Ok(()));
        assert_eq!(
            shell.engine.send(EngineCommand::PlacePick {
                nslc: Nslc::new("TW", "NACB", "", "BHZ"),
                phase: Phase::P,
                time: 1.7e9 - 1000.0,
            }),
            Ok(())
        );
        // The edit is in the engine, but the forwarder has not forwarded it.
        assert!(shell.engine.workspace_dirty().unwrap_or(true));
        let retained_dirty = || {
            shell.retained_notice("event").is_some_and(|notice| {
                notice["event"]["dirty"].as_bool() == Some(true)
                    || notice["event"]["events"].as_array().is_some_and(|events| {
                        events.iter().any(|e| e["dirty"].as_bool() == Some(true))
                    })
            })
        };
        assert!(!retained_dirty(), "retained must stay clean while paused");
        assert!(!hub.ask_desk(&label), "no page can answer");
        resume_forwarder_for_test(&shell);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !retained_dirty() {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            retained_dirty(),
            "the edit must reach the retained notices once disarmed"
        );
        hub.shutdown_all();
    }

    /// `open_manual_window{event}` asks the hub which manual windows have
    /// unsaved changes: their latest `event` notice says so. A reference
    /// handed to one window reaches that page only, once, and waits for a
    /// page that has not subscribed yet.
    #[test]
    fn manual_desks_report_unsaved_changes_and_a_hand_off_reaches_one_page() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None);
        let (label1, file1) = hub.create_manual_shell().expect("manual 1 starts");
        let (label2, _file2) = hub.create_manual_shell().expect("manual 2 starts");
        let mut desks = hub.manual_desks();
        desks.sort();
        assert_eq!(
            desks,
            vec![(label1.clone(), false), (label2.clone(), false)]
        );

        assert_eq!(file1.engine.send(EngineCommand::NewEvent), Ok(()));
        assert_eq!(
            file1.engine.send(EngineCommand::PlacePick {
                nslc: Nslc::new("TW", "NACB", "", "BHZ"),
                phase: Phase::P,
                time: 1.7e9 - 1000.0,
            }),
            Ok(())
        );
        let mut desks = hub.manual_desks();
        desks.sort();
        assert_eq!(desks, vec![(label1.clone(), true), (label2.clone(), false)]);
        assert_eq!(
            crate::review::choose_desk(true, &desks),
            crate::review::DeskChoice::Reuse(label2.clone())
        );

        // To a subscribed page: that page only, not retained.
        let reference = crate::review::EventRef::parse(&json!({
            "kind": "auto", "id": "qn-a", "time": 100.0, "stations": ["TW.NACB"],
        }))
        .expect("reference");
        // The engines send notices of their own meanwhile.
        let reviews = |rx: &mpsc::Receiver<Value>| -> Vec<Value> {
            rx.try_iter().filter(|n| n["type"] == "review").collect()
        };
        let (page1, rx1) = page_channel();
        let (heli, heli_rx) = page_channel();
        lock(&file1.notices).insert(label1.clone(), page1);
        lock(&file1.notices).insert("helicorder-1".into(), heli);
        file1.hand_off(&label1, reference.notice());
        assert_eq!(reviews(&rx1), [reference.notice()]);
        assert!(reviews(&heli_rx).is_empty());
        assert!(
            lock(&file1.last_notice)
                .as_ref()
                .is_none_or(|last| last["type"] != "review")
        );
        assert!(lock(&file1.handoffs).is_empty());

        // To a page still loading: once, when it subscribes, right after
        // what it would have got anyway: the retained notices and the last
        // one, counted under the pages' lock, so none comes between.
        let shell2 = hub.shell_for(&label2).expect("manual 2");
        shell2.hand_off(&label2, reference.notice());
        let (counted, replayed) = mpsc::channel();
        let counting = Arc::clone(&shell2);
        *lock(&shell2.subscribe_hook) = Some(Box::new(move || {
            let retained = lock(&counting.retained).in_order();
            let last = lock(&counting.last_notice).clone();
            let more = last.is_some_and(|last| !retained.iter().any(|n| Arc::ptr_eq(n, &last)));
            let count = retained.len() + usize::from(more);
            counted.send(count).expect("the test waits");
        }));
        let (page2, rx2) = page_channel();
        shell2.subscribe_events(&label2, page2).expect("subscribe");
        let got: Vec<Value> = rx2.try_iter().collect();
        let replayed = replayed.try_recv().expect("the replay was counted");
        assert_eq!(got.get(replayed), Some(&reference.notice()), "{got:?}");
        assert!(
            got[..replayed].iter().any(|n| n["type"] == "config"),
            "{got:?}"
        );
        assert_eq!(
            got.iter().filter(|n| n["type"] == "review").count(),
            1,
            "{got:?}"
        );
        let (again, rx_again) = page_channel();
        shell2
            .subscribe_events(&label2, again)
            .expect("subscribe again");
        assert!(reviews(&rx_again).is_empty());

        hub.shutdown_all();
    }

    /// A helicorder or analysis window belongs to the window it was opened
    /// from, or that one's owner. Once closed, its page is forgotten: no
    /// later notice is sent to it.
    #[test]
    fn a_closed_child_window_is_forgotten() {
        let hub = smoke_hub();
        let named = |a: &str, b: &str| Ok((a.to_owned(), b.to_owned()));
        assert_eq!(
            hub.register_helicorder("main"),
            named("helicorder-1", "main")
        );
        assert_eq!(
            hub.register_analysis("helicorder-1"),
            named("analysis-1", "main")
        );
        for label in ["helicorder-1", "analysis-1"] {
            let shell = hub.notice_shell_for(label).expect("the owner's shell");
            assert!(Arc::ptr_eq(&shell, &hub.live));
            let (page, _rx) = page_channel();
            shell.subscribe_events(label, page).expect("subscribe");
            assert!(lock(&hub.live.notices).contains_key(label));
            hub.window_closed(label);
            assert!(!lock(&hub.live.notices).contains_key(label));
            assert!(hub.shell_for(label).is_err());
        }

        // A manual window's go with it.
        let (manual, _shell) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(
            hub.register_analysis(&manual),
            named("analysis-2", "manual-1")
        );
        assert!(hub.register_analysis("manual-9").is_err());
        assert_eq!(hub.take_children(&manual), ["analysis-2"]);
        assert!(hub.take_children(&manual).is_empty());
        hub.shutdown_all();
    }

    /// Answers every HTTP request with 204 (FDSN's "no data") and counts the
    /// station-service queries, so the test never leaves the machine.
    fn fdsn_stub() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind FDSN stub");
        let url = format!("http://{}", listener.local_addr().expect("stub address"));
        let queries = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&queries);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if String::from_utf8_lossy(&buf[..n]).contains("/fdsnws/station/") {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        (url, queries)
    }

    /// A local port with nothing listening: the SeedLink link fails at once.
    fn closed_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.local_addr().expect("address").port()
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "timed out waiting for {what}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn monitor_field(shell: &Shell, field: &str) -> Value {
        shell
            .retained_notice("monitor")
            .as_ref()
            .map_or(Value::Null, |notice| notice["monitor"][field].clone())
    }

    /// The monitor's commands from a manual window reach the live
    /// engine. The source and NTP commands are settings now, and their own
    /// tests send them from a manual window too
    /// (`source_commands_from_any_window_reach_the_live_engine`,
    /// `set_time_from_a_file_window_changes_the_shared_clock`).
    #[test]
    fn file_windows_send_monitor_commands_to_the_live_shell() {
        let live = Arc::new(shell_with(Mode::Normal, None));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(from, "manual-1");

        counted_source(&hub);
        let now = hub.live.engine.inspect().expect("live inspect");
        assert_eq!(now.source, "P1 local");

        // Monitor settings: excluding TW.P1T empties the live monitor.
        wait_for("the live monitor to count TW.P1T", || {
            monitor_field(&hub.live, "stations_total") == json!(1)
        });
        let settings = MonitorSettings {
            exclude: vec!["TW.P1T".into()],
            ..MonitorSettings::default()
        };
        hub.monitor_command(&from, MonitorCommand::Configure(settings))
            .expect("monitor_configure");
        wait_for("the live monitor to drop TW.P1T", || {
            monitor_field(&hub.live, "stations_total") == json!(0)
        });
        hub.monitor_command(&from, MonitorCommand::Start)
            .expect("monitor_start");
        wait_for("the live monitor to start", || {
            !matches!(
                monitor_field(&hub.live, "state").as_str(),
                Some("stopped") | None
            )
        });
        hub.monitor_command(&from, MonitorCommand::Stop)
            .expect("monitor_stop");
        wait_for("the live monitor to stop", || {
            monitor_field(&hub.live, "state") == json!("stopped")
        });
        let replay = MonitorCommand::Replay {
            t0: 100.0,
            t1: 760.0,
            speed: 20.0,
        };
        assert!(hub.monitor_command(&from, replay).is_err());

        // None of it reached the manual engine.
        let untouched = manual.engine.inspect().expect("manual inspect");
        assert_eq!(untouched.source, "");
        assert!(untouched.subscribed.is_empty());
        assert!(
            manual.retained_notice("monitor").is_none(),
            "a monitor command reached the manual engine"
        );

        hub.shutdown_all();
    }

    /// A live source the monitor counts: one station, three components, on
    /// a closed local port with no FDSN, so nothing leaves the machine.
    fn counted_source(hub: &ShellHub) {
        let mut streams: Vec<Nslc> = ["TW.P1T..HHZ", "TW.P1T..HHN", "TW.P1T..HHE"]
            .iter()
            .map(|code| Nslc::parse(code).expect("channel code"))
            .collect();
        streams.sort();
        let source: DataSourceConfig = serde_json::from_value(json!({
            "id": "p1",
            "name": "P1 local",
            "protocol": "seedlink",
            "endpoint": format!("127.0.0.1:{}", closed_port()),
            "fdsn": "",
            "streams": streams,
        }))
        .expect("source config");
        hub.live
            .send(EngineCommand::ConnectSources(vec![source]))
            .expect("connect the source");
    }

    #[test]
    fn monitor_configure_from_any_window_persists_only_valid_settings() {
        let live = Arc::new(shell_with(Mode::Normal, None));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        manual
            .subscribe_events(&from, file_page)
            .expect("manual subscribes");
        counted_source(&hub);
        wait_for("the live monitor to count TW.P1T", || {
            monitor_field(&hub.live, "stations_total") == json!(1)
        });

        // From the file window: validated, stored in its normal form, sent
        // to every window, and applied by the live monitor.
        let settings = MonitorSettings {
            notify_magnitude: 4.5,
            autostart: false,
            exclude: vec![" tw.p1t ".into(), "TW.P1T".into()],
            ..MonitorSettings::default()
        };
        hub.monitor_command(&from, MonitorCommand::Configure(settings))
            .expect("monitor_configure");
        let stored = MonitorSettings {
            notify_magnitude: 4.5,
            autostart: false,
            exclude: vec!["TW.P1T".into()],
            ..MonitorSettings::default()
        };
        let view = hub.shared.config.view().expect("view");
        assert_eq!(view.monitor, stored);
        for rx in [&main_rx, &file_rx] {
            let (config, _) = config_until(rx, view.revision);
            assert_eq!(config["monitor"]["exclude"], json!(["TW.P1T"]));
            assert_eq!(config["monitor"]["notify_magnitude"], json!(4.5));
        }
        wait_for("the live monitor to leave TW.P1T out", || {
            monitor_field(&hub.live, "stations_total") == json!(0)
        });

        // Out of range or a bad station code: refused with the reason;
        // nothing is stored and no engine gets it.
        let refused = [
            MonitorSettings {
                step_s: 0.0,
                ..MonitorSettings::default()
            },
            MonitorSettings {
                window_s: 4_000.0,
                ..MonitorSettings::default()
            },
            MonitorSettings {
                notify_magnitude: 10.5,
                ..MonitorSettings::default()
            },
            MonitorSettings {
                exclude: vec!["not a code".into()],
                ..MonitorSettings::default()
            },
        ];
        for (caller, bad) in [from.as_str(), "main", from.as_str(), "main"]
            .into_iter()
            .zip(refused)
        {
            let err = hub
                .monitor_command(caller, MonitorCommand::Configure(bad.clone()))
                .expect_err("invalid settings");
            assert!(err.contains("invalid settings"), "{bad:?}: {err}");
        }
        let after = hub.shared.config.view().expect("view");
        assert_eq!(after.revision, view.revision);
        assert_eq!(after.monitor, stored);
        thread::sleep(Duration::from_millis(300));
        assert_eq!(
            monitor_field(&hub.live, "stations_total"),
            json!(0),
            "a refused configure reached the live monitor"
        );

        // From main and from a helicorder window too; an unknown window is
        // refused.
        hub.monitor_command(
            "main",
            MonitorCommand::Configure(MonitorSettings::default()),
        )
        .expect("from main");
        assert_eq!(
            hub.shared.config.view().expect("view").monitor,
            MonitorSettings::default()
        );
        wait_for("the live monitor to count TW.P1T again", || {
            monitor_field(&hub.live, "stations_total") == json!(1)
        });
        let (heli, _owner) = hub.register_helicorder(&from).expect("helicorder");
        hub.monitor_command(&heli, MonitorCommand::Configure(stored.clone()))
            .expect("from a helicorder window");
        assert_eq!(hub.shared.config.view().expect("view").monitor, stored);
        let before = hub.shared.config.view().expect("view").revision;
        assert!(
            hub.monitor_command("manual-99", MonitorCommand::Configure(stored))
                .is_err()
        );
        assert_eq!(hub.shared.config.view().expect("view").revision, before);

        assert!(
            manual.retained_notice("monitor").is_none(),
            "a monitor command reached the manual engine"
        );
        hub.shutdown_all();
    }

    #[test]
    fn set_time_from_a_file_window_changes_the_shared_clock() {
        let first = NtpProbe::spawn();
        let second = NtpProbe::spawn();
        let store = Store::in_memory().expect("store");
        ConfigStore::new(store.clone())
            .apply(set("time", json!({"ntp_server": first.addr})))
            .expect("set time");
        let shared = SharedState::new(
            store,
            ClockSpec::Ntp {
                host: None,
                fallbacks: Vec::new(),
            },
        )
        .expect("shared state");
        let live = Arc::new(shell_on(Mode::Normal, shared));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");
        let (page, rx) = page_channel();
        manual
            .subscribe_events(&from, page)
            .expect("manual subscribes");
        assert_eq!(ntp_json(&hub.live)["server"], json!(first.addr));

        // `set{time}` from the file window: stored trimmed, sent to every
        // window, and the one clock switches.
        let view = run(
            &hub.live,
            &from,
            set(
                "time",
                json!({"ntp_server": format!("  {}  ", second.addr)}),
            ),
        )
        .expect("set time");
        assert_eq!(view.time.ntp_server.as_deref(), Some(second.addr.as_str()));
        let (config, _) = config_until(&rx, view.revision);
        assert_eq!(config["time"]["ntp_server"], json!(second.addr));
        wait_for("the shared clock to switch", || {
            ntp_json(&manual)["server"] == json!(second.addr)
        });
        assert_eq!(ntp_json(&hub.live)["server"], json!(second.addr));

        // An invalid host is refused: the setting and the clock stay.
        let err = run(
            &hub.live,
            &from,
            set("time", json!({"ntp_server": "time host"})),
        )
        .expect_err("a host with a space");
        assert!(err.contains("invalid settings"), "{err}");
        let held = hub.shared.config.view().expect("view").time.ntp_server;
        assert_eq!(held.as_deref(), Some(second.addr.as_str()));

        // Another section leaves the clock alone.
        let view =
            run(&hub.live, &from, set("map", json!({"show_labels": false}))).expect("set map");
        config_until(&rx, view.revision);
        assert_eq!(ntp_json(&manual)["server"], json!(second.addr));

        // `set{time}` from the main window points the clock at the host
        // too.
        run(
            &hub.live,
            "main",
            set("time", json!({"ntp_server": first.addr})),
        )
        .expect("set time from main");
        wait_for("the clock to follow the new host", || {
            ntp_json(&hub.live)["server"] == json!(first.addr)
        });
        assert_eq!(ntp_json(&manual)["server"], json!(first.addr));
        hub.shutdown_all();
    }

    /// Stores `sources` in this order from the main window, each replacing
    /// the configured source of its id in place or added last.
    fn store_sources(live: &Shell, sources: Vec<Value>) -> ConfigView {
        let mut view = None;
        for source in sources {
            view = Some(
                run(live, "main", ConfigCommand::SourceUpsert { source }).expect("source_upsert"),
            );
        }
        view.expect("at least one source")
    }

    fn set(section: &str, patch: Value) -> ConfigCommand {
        ConfigCommand::Set {
            section: section.into(),
            patch: patch.as_object().cloned().expect("patch object"),
            base_revision: None,
        }
    }

    /// `set{workspace}` from the stored workspace revision, as the main
    /// window sends it.
    fn set_workspace(hub: &ShellHub, patch: Value) -> ConfigCommand {
        let view = hub.shared.config.view().expect("view");
        ConfigCommand::Set {
            section: "workspace".into(),
            patch: patch.as_object().cloned().expect("patch object"),
            base_revision: Some(
                view.section_revisions
                    .get("workspace")
                    .copied()
                    .unwrap_or(0),
            ),
        }
    }

    fn smoke_hub() -> Arc<ShellHub> {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        ShellHub::new(live, None, None)
    }

    /// The revisions of the `config` notices a page gets, until the one with
    /// `revision`, which is returned.
    fn config_until(rx: &mpsc::Receiver<Value>, revision: u64) -> (Value, Vec<u64>) {
        let mut seen = Vec::new();
        loop {
            let notice = rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("no config notice with revision {revision}"));
            if notice["type"] != json!("config") {
                continue;
            }
            let got = notice["config"]["revision"].as_u64().expect("revision");
            seen.push(got);
            if got == revision {
                return (notice["config"].clone(), seen);
            }
            assert!(got < revision, "revision {got} came before {revision}");
        }
    }

    fn retained_revision(shell: &Shell) -> Option<u64> {
        shell
            .retained_notice("config")
            .as_ref()
            .and_then(|notice| notice["config"]["revision"].as_u64())
    }

    #[test]
    fn config_notice_reaches_live_and_file_windows() {
        let hub = smoke_hub();
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        assert!(Arc::ptr_eq(&hub.live.shared, &file.shared));
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        // A change from the manual window reaches both windows, and so does
        // one from main.
        let view =
            run(&hub.live, &label, set("map", json!({"show_labels": false}))).expect("set map");
        assert!(!view.map.show_labels);
        for rx in [&main_rx, &file_rx] {
            let (config, _) = config_until(rx, view.revision);
            assert_eq!(config["map"]["show_labels"], json!(false));
            assert!(config.get("workspace").is_none(), "{config}");
        }
        let view = run(
            &hub.live,
            "main",
            set("display", json!({"pick_display": "current"})),
        )
        .expect("set display");
        for rx in [&main_rx, &file_rx] {
            let (config, _) = config_until(rx, view.revision);
            assert_eq!(config["display"]["pick_display"], json!("current"));
        }

        // A workspace-only commit and emptying the caches send no notice;
        // the next settings change does.
        let workspace = run(
            &hub.live,
            "main",
            set_workspace(&hub, json!({"live_span_s": 120})),
        )
        .expect("set workspace");
        let cleared = run(&hub.live, "main", ConfigCommand::ClearCaches).expect("clear caches");
        assert_eq!(cleared.revision, workspace.revision + 1);
        let view = run(
            &hub.live,
            "main",
            ConfigCommand::ChannelPrefsSet {
                nslc: "tw.nacb..bhz".into(),
                spectro_db: None,
                spectro_window_s: Some(Some(4.0)),
            },
        )
        .expect("channel prefs");
        for rx in [&main_rx, &file_rx] {
            let (config, seen) = config_until(rx, view.revision);
            assert_eq!(
                config["channel_prefs"]["TW.NACB.--.BHZ"]["spectro_window_s"],
                json!(4.0)
            );
            assert!(!seen.contains(&workspace.revision), "{seen:?}");
            assert!(!seen.contains(&cleared.revision), "{seen:?}");
        }
        assert_eq!(retained_revision(&hub.live), Some(view.revision));
        assert_eq!(retained_revision(&file), Some(view.revision));
        hub.shutdown_all();
    }

    #[test]
    fn late_subscriber_gets_the_config() {
        let hub = smoke_hub();
        let first = hub.shared.config.view().expect("first view");
        // The first view is retained before any page subscribes.
        assert_eq!(retained_revision(&hub.live), Some(first.revision));

        let view = run(&hub.live, "main", set("map", json!({"base": "terrain"}))).expect("set map");
        wait_for("the live shell to retain the new view", || {
            retained_revision(&hub.live) == Some(view.revision)
        });
        let (page, rx) = page_channel();
        hub.live
            .subscribe_events("main", page)
            .expect("main subscribes");
        let notice = rx.recv_timeout(Duration::from_secs(2)).expect("replay");
        assert_eq!(notice["type"], json!("config"));
        assert_eq!(notice["config"]["revision"], json!(view.revision));
        assert_eq!(notice["config"]["map"]["base"], json!("terrain"));

        // A manual window opened later holds the view before its page
        // subscribes.
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(retained_revision(&file), Some(view.revision));
        let (page, rx) = page_channel();
        file.subscribe_events(&label, page)
            .expect("manual subscribes");
        let notice = rx.recv_timeout(Duration::from_secs(2)).expect("replay");
        assert_eq!(notice["type"], json!("config"));
        assert_eq!(notice["config"]["map"]["base"], json!("terrain"));

        // An older view, published late, never replaces the retained one.
        publish_notice(&file, config_notice(&first));
        assert_eq!(retained_revision(&file), Some(view.revision));
        hub.shutdown_all();
    }

    /// `config_command` edits the Discord webhooks like any section, and
    /// `discord_test` answers with text for the user, the URL masked. The
    /// smoke engine posts to a closed port: nothing reaches Discord.
    #[test]
    fn discord_settings_and_test_messages_go_through_config_command() {
        const TOKEN: &str = "DeskT0ken-secret_value";
        let hub = smoke_hub();
        let url = format!("https://discord.com/api/webhooks/31/{TOKEN}");
        let view = run(
            &hub.live,
            "main",
            set(
                "discord",
                json!({ "webhooks": [{ "label": "主頻道", "url": url }], "update_mode": "edit" }),
            ),
        )
        .expect("set discord");
        assert_eq!(view.discord.webhooks[0].url, url);
        assert_eq!(view.discord.update_mode, qn_engine::UpdateMode::Edit);
        let test = |index: Option<usize>, url: Option<String>| {
            run(&hub.live, "main", ConfigCommand::DiscordTest { index, url })
        };
        let mut errors = Vec::new();
        for (index, url, wants) in [
            (None, None, "index or url"),
            (Some(4), None, "no webhook 4"),
            (
                None,
                Some(format!("https://example.com/api/webhooks/1/{TOKEN}")),
                "Discord webhook URL",
            ),
            (Some(0), None, "…/webhooks/31/****"),
        ] {
            let err = test(index, url).expect_err("refused");
            assert!(err.contains(wants), "{err}");
            errors.push(err);
        }
        assert!(errors.iter().all(|e| !e.contains(TOKEN)), "{errors:?}");
    }

    #[test]
    fn manual_shell_reports_the_shared_ntp_server() {
        let first = NtpProbe::spawn();
        let second = NtpProbe::spawn();
        // The one clock starts on the stored `time.ntp_server`.
        let store = Store::in_memory().expect("store");
        ConfigStore::new(store.clone())
            .apply(set("time", json!({"ntp_server": first.addr})))
            .expect("set time");
        let shared = SharedState::new(
            store,
            ClockSpec::Ntp {
                host: None,
                fallbacks: Vec::new(),
            },
        )
        .expect("shared state");
        let live = Arc::new(shell_on(Mode::Normal, shared));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");

        // The manual engine reads the shared NTP clock, not the system one.
        assert_eq!(ntp_json(&manual)["server"], json!(first.addr));
        wait_for("the shared clock to sync", || {
            ntp_json(&manual)["synced"] == json!(true)
        });
        assert_eq!(ntp_json(&manual), ntp_json(&hub.live));

        // Display: a server set from the manual window shows in both.
        run(
            &hub.live,
            &from,
            set("time", json!({"ntp_server": second.addr})),
        )
        .expect("set time");
        wait_for("the shared clock to switch", || {
            ntp_json(&manual)["server"] == json!(second.addr)
        });
        assert_eq!(ntp_json(&hub.live)["server"], json!(second.addr));

        // Closing the manual window leaves the clock running; quitting stops it.
        hub.remove_file_shell(&from);
        assert!(hub.shared.set_ntp_server(&first.addr));
        hub.shutdown_all();
        assert!(!hub.shared.set_ntp_server(&second.addr));
    }

    /// The log window has no engine: its page subscribes to the live
    /// shell, gets the retained settings view at once and each change after,
    /// so its theme and language follow `general` (docs/STATE.md, "The shell hub").
    #[test]
    fn the_log_window_follows_the_live_shell() {
        let hub = smoke_hub();
        assert!(hub.shell_for(LOG_WINDOW).is_err(), "it runs no commands");
        let shell = hub.notice_shell_for(LOG_WINDOW).expect("log notices");
        assert!(Arc::ptr_eq(&shell, &hub.live));

        let (page, rx) = page_channel();
        shell
            .subscribe_events(LOG_WINDOW, page)
            .expect("the log window subscribes");
        let at = hub.shared.config.view().expect("view").revision;
        config_until(&rx, at);
        let view =
            run(&hub.live, "main", set("general", json!({"theme": "light"}))).expect("set general");
        let (config, _) = config_until(&rx, view.revision);
        assert_eq!(config["general"]["theme"], json!("light"));

        hub.window_closed(LOG_WINDOW);
        assert!(!lock(&hub.live.notices).contains_key(LOG_WINDOW));
        assert!(hub.notice_shell_for("manual-99").is_err());
        hub.shutdown_all();
    }

    #[test]
    fn set_workspace_only_from_main() {
        let hub = smoke_hub();
        let (label, _file) = hub.create_manual_shell().expect("manual starts");
        let (heli, _owner) = hub.register_helicorder("main").expect("helicorder");
        let patch = json!({"live_span_s": 120});
        let before = hub.shared.config.view().expect("view").revision;
        for caller in [label.as_str(), heli.as_str()] {
            let err = run(&hub.live, caller, set_workspace(&hub, patch.clone()))
                .expect_err("only main writes the workspace");
            assert!(err.contains("main window"), "{err}");
        }
        assert_eq!(hub.shared.config.view().expect("view").revision, before);

        let view = run(&hub.live, "main", set_workspace(&hub, patch)).expect("main writes");
        assert_eq!(view.revision, before + 1);
        let got = run(
            &hub.live,
            "main",
            ConfigCommand::Get {
                include: vec![ViewPart::Workspace],
            },
        )
        .expect("get");
        assert_eq!(got.workspace.expect("workspace")["live_span_s"], json!(120));

        // Other sections may be set from any window.
        let view = run(
            &hub.live,
            &label,
            set("stations", json!({"picker_mode": "list"})),
        )
        .expect("set stations");
        assert_eq!(
            serde_json::to_value(&view.stations).expect("json")["picker_mode"],
            json!("list")
        );
        hub.shutdown_all();
    }

    /// The history selection is app-wide. A manual window sets it and every
    /// window gets it; removing a source drops its keys everywhere, and a fetch
    /// that still names the source is refused before it reaches an engine.
    #[test]
    fn removed_source_prunes_selection() {
        let hub = smoke_hub();
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        // Nothing listens on the source's port: nothing leaves the machine.
        let local = json!({
            "id": "local",
            "name": "Local",
            "protocol": "fdsn",
            "auto_connect": false,
            "endpoint": format!("http://127.0.0.1:{}", closed_port()),
        });
        let view = run(
            &hub.live,
            "main",
            ConfigCommand::SourceUpsert { source: local },
        )
        .expect("upsert");
        assert!(view.history_sources.iter().any(|h| h.id == "local"));

        let chosen = json!(["local|TW.NACB", "earthscope-tw-fdsn|TW.SSLB"]);
        let view = run(
            &hub.live,
            &label,
            set("stations", json!({ "history_selection": chosen })),
        )
        .expect("set stations");
        for rx in [&main_rx, &file_rx] {
            let (config, _) = config_until(rx, view.revision);
            assert_eq!(config["stations"]["history_selection"], chosen);
        }

        let view = run(
            &hub.live,
            "main",
            ConfigCommand::SourceRemove { id: "local".into() },
        )
        .expect("remove");
        assert_eq!(
            view.stations.history_selection,
            ["earthscope-tw-fdsn|TW.SSLB"]
        );
        assert!(view.history_sources.iter().all(|h| h.id != "local"));
        for rx in [&main_rx, &file_rx] {
            let (config, _) = config_until(rx, view.revision);
            assert_eq!(
                config["stations"]["history_selection"],
                json!(["earthscope-tw-fdsn|TW.SSLB"])
            );
        }

        let nacb = Nslc::parse("TW.NACB.*.*").expect("code");
        let err = file
            .fetch_history(
                1_700_000_000.0,
                1_700_000_600.0,
                vec![qn_engine::HistorySourceRequest {
                    source_id: "local".into(),
                    channels: vec![nacb],
                }],
            )
            .expect_err("the source is gone");
        assert!(err.ends_with("local"), "{err}");
        assert!(
            file.retained_notice("history").is_none(),
            "nothing was fetched"
        );
        hub.shutdown_all();
    }

    /// The source status rows of the live shell's last `sources` notice.
    fn source_phases(shell: &Shell) -> Vec<(String, String)> {
        shell
            .retained_notice("sources")
            .as_ref()
            .and_then(|notice| notice["sources"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .map(|s| {
                let text = |key: &str| s[key].as_str().unwrap_or_default().to_owned();
                (text("id"), text("phase"))
            })
            .collect()
    }

    #[test]
    fn source_commands_from_any_window_reach_the_live_engine() {
        let live = Arc::new(shell_with(Mode::Normal, None));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");

        // The built-ins are switched off and point at a closed local port:
        // nothing here leaves the machine.
        let (fdsn, station_queries) = fdsn_stub();
        let local = |id: &str, name: &str, enabled: bool, stream: &str| {
            json!({
                "id": id,
                "name": name,
                "protocol": "seedlink",
                "enabled": enabled,
                "auto_connect": enabled,
                "endpoint": format!("127.0.0.1:{}", closed_port()),
                "fdsn": if enabled { fdsn.clone() } else { String::new() },
                "streams": [stream],
            })
        };
        let mut sources = vec![
            local(
                qn_engine::sources::EARTHSCOPE_SOURCE_ID,
                "off",
                false,
                "TW.A..HHZ",
            ),
            local(
                qn_engine::sources::EXPTECH_SOURCE_ID,
                "off",
                false,
                "TW.A..HHZ",
            ),
        ];
        sources.push(local("p1", "P1 local", true, "TW.P1T..HHZ"));
        let view = store_sources(&hub.live, sources);
        for s in &view.sources {
            assert!(
                !s.enabled || s.endpoint.starts_with("127.0.0.1:"),
                "{} reaches {}",
                s.id,
                s.endpoint
            );
        }
        let p1 = vec![Nslc::parse("TW.P1T..HHZ").expect("code")];
        let inspect = || hub.live.engine.inspect().expect("live inspect");

        // Apply, from the manual window, connects the live engine and
        // records the sources as applied.
        let view = run(&hub.live, &from, ConfigCommand::SourcesApply).expect("apply");
        assert!(!view.needs_apply);
        assert_eq!(inspect().source, "P1 local");
        assert_eq!(inspect().subscribed, p1);

        // An edit is saved and waits for Apply; nothing reconnects.
        let view = run(
            &hub.live,
            &from,
            ConfigCommand::SourceUpsert {
                source: local("p2", "P2 local", true, "TW.P2T..HHZ"),
            },
        )
        .expect("upsert");
        assert!(view.needs_apply);
        assert_eq!(inspect().source, "P1 local");

        // Per-source disconnect keeps the settings and a status row.
        let view = run(
            &hub.live,
            &from,
            ConfigCommand::SourceDisconnect { id: "p1".into() },
        )
        .expect("disconnect p1");
        assert!(view.sources.iter().any(|s| s.id == "p1" && s.enabled));
        assert_eq!(inspect().source, "");
        wait_for("p1's disconnected row", || {
            source_phases(&hub.live) == [("p1".to_owned(), "disconnected".to_owned())]
        });

        // Per-source connect: p1 as applied, p2 as saved.
        run(
            &hub.live,
            &from,
            ConfigCommand::SourceConnect { id: "p1".into() },
        )
        .expect("connect p1");
        run(
            &hub.live,
            "main",
            ConfigCommand::SourceConnect { id: "p2".into() },
        )
        .expect("connect p2");
        assert_eq!(inspect().source, "P1 local +1");
        let err = run(
            &hub.live,
            "main",
            ConfigCommand::SourceConnect {
                id: qn_engine::sources::EARTHSCOPE_SOURCE_ID.into(),
            },
        )
        .expect_err("a disabled source");
        assert!(err.contains("disabled"), "{err}");
        let err = run(
            &hub.live,
            "main",
            ConfigCommand::SourceConnect { id: "nope".into() },
        )
        .expect_err("an unknown source");
        assert!(err.contains("no source"), "{err}");

        // Refreshing p1's FDSN metadata queries the stub again.
        wait_for("p1's station query", || {
            station_queries.load(Ordering::SeqCst) >= 1
        });
        let before = station_queries.load(Ordering::SeqCst);
        run(
            &hub.live,
            &from,
            ConfigCommand::SourceRefreshFdsn { id: "p1".into() },
        )
        .expect("refresh");
        wait_for("the refreshed station query", || {
            station_queries.load(Ordering::SeqCst) > before
        });

        // Disconnect all, then connect all again.
        run(&hub.live, &from, ConfigCommand::SourcesDisconnectAll).expect("disconnect all");
        assert_eq!(inspect().phase, LinkPhase::Disconnected);
        assert_eq!(inspect().source, "");
        run(&hub.live, &from, ConfigCommand::SourcesConnectAll).expect("connect all");
        assert_eq!(inspect().source, "P1 local +1");

        // None of it reached the manual engine.
        let untouched = manual.engine.inspect().expect("manual inspect");
        assert_eq!(untouched.source, "");
        assert!(untouched.subscribed.is_empty());
        hub.shutdown_all();
    }

    /// Answers every HTTP request with 204 and keeps each request line, so
    /// the test sees what was asked and nothing leaves the machine.
    fn fdsn_recorder() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind FDSN recorder");
        let url = format!(
            "http://{}",
            listener.local_addr().expect("recorder address")
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                if let Some(line) = head.lines().next() {
                    lock(&log).push(line.to_owned());
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        (url, seen)
    }

    /// Analysing data in a manual window asked that window's engine
    /// for its FDSN endpoints, and a manual engine runs no sources, so a
    /// missing response was never fetched. The endpoints now come from the
    /// configured sources, in priority order, for any window.
    #[test]
    fn analyze_from_manual_window_uses_configured_fdsn() {
        let hub = smoke_hub();
        let (fdsn, seen) = fdsn_recorder();
        // The built-ins are off; the one enabled source is the recorder.
        let off = |id: &str| {
            json!({
                "id": id,
                "name": "off",
                "protocol": "seedlink",
                "enabled": false,
                "auto_connect": false,
                "endpoint": format!("127.0.0.1:{}", closed_port()),
                "fdsn": "",
            })
        };
        let sources = vec![
            off(qn_engine::sources::EARTHSCOPE_SOURCE_ID),
            off(qn_engine::sources::EXPTECH_SOURCE_ID),
            json!({
                "id": "archive",
                "name": "Local archive",
                "protocol": "fdsn",
                "auto_connect": false,
                "endpoint": fdsn,
            }),
        ];
        let view = store_sources(&hub.live, sources);
        assert_eq!(
            qn_engine::sources::fdsn_endpoints_in_priority(&view.sources),
            std::slice::from_ref(&fdsn),
            "only the recorder may be asked"
        );

        // A manual window shows a file of a station nobody has a response for.
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let dir = temp_dir("hub-analyze-manual");
        let path = dir.join("qzz9.ascii");
        let samples: Vec<String> = (0..400)
            .map(|i| format!("{:.1}", (f64::from(i) * 0.3).sin() * 100.0))
            .collect();
        std::fs::write(
            &path,
            format!(
                "TIMESERIES XQ_QZZ9_00_HHZ_D, 400 samples, 20 sps, 2026-12-13T08:00:00.000000, SLIST, FLOAT, COUNTS\n{}\n",
                samples.join("\n")
            ),
        )
        .expect("write the file");
        file.load_mseed(vec![path], false).expect("import the file");
        wait_for("the file to load", || {
            file.retained_notice("mseed_loaded").is_some()
        });

        let report = hub
            .shell_for(&label)
            .expect("manual shell")
            .analyze_channel(
                "XQ.QZZ9.00.HHZ".into(),
                None,
                None,
                qn_engine::CalibrationMode::Auto,
            )
            .expect("analysis");
        assert!(!report.calibrated, "no response anywhere");
        let asked: Vec<String> = lock(&seen).clone();
        assert!(
            asked.iter().any(|line| line.contains("/fdsnws/station/")
                && line.contains("level=response")
                && line.contains("QZZ9")),
            "the configured FDSN was asked for the response: {asked:?}"
        );
        hub.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A manual engine does not fetch the catalogue, so its window
    /// showed "loading" until a refresh fetched a second copy. The live
    /// shell's `catalog` notices now reach every manual window, at once when
    /// it opens and after each change, and a refresh from a manual window
    /// reaches the live engine, which owns the catalogue.
    #[test]
    fn live_catalog_reaches_file_windows() {
        let hub = smoke_hub();
        spawn_forwarder(&hub.live);
        let state = |shell: &Shell| {
            shell
                .retained_notice("catalog")
                .as_ref()
                .map(|notice| notice["catalog"]["state"].clone())
        };
        // The smoke catalogue points at a closed local port: it fails.
        wait_for("the live catalogue", || {
            state(&hub.live) == Some(json!("failed"))
        });

        let (label, file) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(
            file.retained_notice("catalog"),
            hub.live.retained_notice("catalog"),
            "a new manual window starts with the live catalogue"
        );

        let (page, rx) = page_channel();
        file.subscribe_events(&label, page)
            .expect("manual subscribes");
        hub.live
            .event_command(EventCommand::RefreshCatalog)
            .expect("refresh");
        // The subscribe replay first (the retained "failed"), then the refresh.
        let refreshed = [json!("loading"), json!("failed")];
        let mut states = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && !states.ends_with(&refreshed) {
            if let Ok(notice) = rx.recv_timeout(Duration::from_millis(50))
                && notice["type"] == "catalog"
            {
                states.push(notice["catalog"]["state"].clone());
            }
        }
        assert!(
            states.ends_with(&refreshed),
            "the manual page follows the live catalogue: {states:?}"
        );

        // A refresh from the manual window goes to the live engine; other
        // event commands stay in the window's own engine.
        let refresh = hub
            .event_shell_for(&label, &EventCommand::RefreshCatalog)
            .expect("route");
        assert!(Arc::ptr_eq(&refresh, &hub.live));
        let own = hub
            .event_shell_for(&label, &EventCommand::NewEvent)
            .expect("route");
        assert!(Arc::ptr_eq(&own, &file));

        hub.remove_file_shell(&label);
        assert_eq!(hub.shells().len(), 1, "a closed window is let go");
        hub.shutdown_all();
    }

    /// Every engine lists the same events folder, so a listing from any of
    /// them goes to every shell: a save in a manual window updates the main
    /// window's list (docs/STATE.md, "Notices"), retained for a page that opens it
    /// later.
    #[test]
    fn a_save_in_a_manual_window_updates_every_saved_events_list() {
        let dir = temp_dir("hub-saved");
        let live = Arc::new(
            Shell::start(Mode::Smoke, smoke_shared(), None, Some(dir.clone()))
                .expect("live starts"),
        );
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, Some(dir.clone()));
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        let listed = |shell: &Shell| {
            shell
                .retained_notice("saved_events")
                .as_ref()
                .and_then(|n| n["items"].as_array().map(Vec::len))
        };
        wait_for("the startup listings", || {
            listed(&hub.live) == Some(0) && listed(&file) == Some(0)
        });

        file.event_command(EventCommand::SaveEvent)
            .expect("save in the manual window");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut got = None;
        while got.is_none() && Instant::now() < deadline {
            if let Ok(notice) = main_rx.recv_timeout(Duration::from_millis(50))
                && notice["type"] == "saved_events"
                && notice["items"]
                    .as_array()
                    .is_some_and(|items| items.len() == 1)
            {
                got = Some(notice);
            }
        }
        let notice = got.expect("the main page gets the new listing");
        assert_eq!(notice["dir"], json!(dir.display().to_string()));
        // Each shell retains the listing on its own thread: the main page's
        // copy can arrive first.
        wait_for("every shell to retain the new listing", || {
            listed(&hub.live) == Some(1) && listed(&file) == Some(1)
        });
        let _ = label;
        hub.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The live engine's `sources` and `status` reach every manual window,
    /// one open before they change and one opened after, at once: its
    /// Settings → 資料來源 shows the live connection (docs/STATE.md, "Notices").
    #[test]
    fn live_source_status_reaches_file_windows() {
        let live = Arc::new(shell_with(Mode::Normal, None));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let (early_label, early) = hub.create_manual_shell().expect("manual starts");
        let (page, rx) = page_channel();
        early
            .subscribe_events(&early_label, page)
            .expect("manual subscribes");

        counted_source(&hub);
        let has_p1 = |shell: &Shell| source_phases(shell).iter().any(|(id, _)| id == "p1");
        wait_for("the live sources", || has_p1(&hub.live));
        // Two empty status slots compare equal: wait for the live status
        // first, so the mirror check below cannot pass before it exists.
        wait_for("the live status", || {
            hub.live
                .retained_notice("status")
                .as_ref()
                .is_some_and(|status| status["source"] == json!("P1 local"))
        });
        let same = |kind: &str| early.retained_notice(kind) == hub.live.retained_notice(kind);
        wait_for("the early window to mirror sources and status", || {
            same("sources") && same("status")
        });
        assert!(has_p1(&early));
        let status = early.retained_notice("status").expect("status");
        assert_eq!(status["source"], json!("P1 local"), "{status}");
        // Its page got them too.
        let mut kinds = Vec::new();
        while let Ok(notice) = rx.recv_timeout(Duration::from_millis(200)) {
            kinds.push(notice["type"].as_str().unwrap_or_default().to_owned());
        }
        assert!(kinds.iter().any(|k| k == "sources"), "{kinds:?}");
        assert!(kinds.iter().any(|k| k == "status"), "{kinds:?}");

        // A window opened later starts with them.
        let (_late_label, late) = hub.create_manual_shell().expect("manual starts");
        assert!(has_p1(&late), "a new manual window starts with the sources");
        assert!(late.retained_notice("status").is_some());

        // A change reaches both.
        hub.live
            .send(EngineCommand::Disconnect)
            .expect("disconnect");
        wait_for("every window to drop the source", || {
            [&hub.live, &early, &late].iter().all(|s| !has_p1(s))
        });
        hub.shutdown_all();
    }

    /// A file of `samples` zeros for `code` (`NET_STA_LOC_CHA`) at 20 Hz, as
    /// ObsPy ASCII, in a new temporary directory, which is returned too.
    fn ascii_file(tag: &str, code: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = temp_dir(tag);
        let path = dir.join(format!("{tag}.ascii"));
        let samples = vec!["0.0"; 200].join("\n");
        std::fs::write(
            &path,
            format!(
                "TIMESERIES {code}_D, 200 samples, 20 sps, 2026-12-13T08:00:00.000000, SLIST, FLOAT, COUNTS\n{samples}\n"
            ),
        )
        .expect("write the file");
        (dir, path)
    }

    /// The `lat` of station `id` in `shell`'s last stations notice.
    fn notice_lat(shell: &Shell, id: &str) -> Option<Value> {
        let notice = shell.retained_notice("stations")?;
        notice["stations"]
            .as_array()?
            .iter()
            .find(|st| st["id"]["sta"] == id)
            .map(|st| st["lat"].clone())
    }

    /// The global catalogue's readiness reached the live engine only.
    /// It now goes to every shell, and a manual window's stations fill in.
    /// The only test of this binary that installs a global catalogue.
    #[test]
    fn global_catalog_ready_reaches_every_shell() {
        let hub = smoke_hub();
        let (_, file) = hub.create_manual_shell().expect("manual starts");
        let (dir, path) = ascii_file("qzg1", "XQ_QZG1_00_HHZ");
        file.load_mseed(vec![path], false).expect("import the file");
        wait_for("the loaded station", || {
            notice_lat(&file, "QZG1") == Some(Value::Null)
        });

        qn_net::set_global_catalog(Arc::new(qn_net::GlobalStationCatalog::parse_tsv(
            "XQ\tQZG1\t23.75\t120.25\t40\tGlobal Ridge\t1\t\n",
        )));
        hub.global_catalog_ready();
        wait_for("the global coordinates", || {
            notice_lat(&file, "QZG1") == Some(json!(23.75))
        });
        hub.shutdown_all();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `responses` notices a page gets, until the one at `revision`,
    /// whose summary is returned; then the `stations` notice the engine
    /// sends when `RefreshResponses` reached it.
    fn responses_until(rx: &mpsc::Receiver<Value>, revision: u64) -> Value {
        let summary = loop {
            let notice = rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("no responses notice at revision {revision}"));
            if notice["type"] != json!("responses") {
                continue;
            }
            let got = notice["revision"].as_u64().expect("revision");
            if got == revision {
                break notice["summary"].clone();
            }
            assert!(got < revision, "revision {got} came before {revision}");
        };
        loop {
            let notice = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the engine refreshed its stations");
            if notice["type"] == json!("stations") {
                return summary;
            }
        }
    }

    fn retained_responses(shell: &Shell) -> Option<(u64, u64)> {
        shell.retained_notice("responses").as_ref().map(|notice| {
            (
                notice["revision"].as_u64().expect("revision"),
                notice["summary"]["epoch_count"].as_u64().expect("count"),
            )
        })
    }

    /// An import, a download, a delete or a clear, from any window or
    /// engine, reaches every window as a `responses` notice (retained, for
    /// a page that subscribes later and a window opened later) and every
    /// engine as `RefreshResponses`. Before, only the analysis window
    /// that imported saw the new summary, and a download reached no one.
    #[test]
    fn responses_notice_reaches_every_window() {
        // The live engine's events reach its page too, as in the app.
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let responses = hub.shared.responses.clone();
        assert_eq!(retained_responses(&hub.live), Some((0, 0)));
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(retained_responses(&file), Some((0, 0)));
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        let dir = temp_dir("hub-responses");
        let xml = |sta: &str| {
            format!(
                r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="{sta}">
    <Channel code="HHZ" locationCode="00" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
            )
        };

        // An import, as the commands make it.
        let file_path = dir.join("qnaa.xml");
        std::fs::write(&file_path, xml("QNAA")).expect("write");
        responses.import_paths(&[file_path]).expect("import");
        let revision = responses.revision().expect("revision");
        for rx in [&main_rx, &file_rx] {
            let summary = responses_until(rx, revision);
            assert_eq!(summary["epoch_count"], json!(1));
            assert_eq!(summary["last_import"]["added"], json!(1));
        }

        // A download, as an engine caches one.
        let downloaded =
            qn_engine::parse_stationxml_responses(&xml("QNBB"), "FDSN (test)").expect("parse");
        responses
            .insert_epochs(downloaded, qn_engine::ResponseOrigin::Fdsn)
            .expect("cache");
        let revision = responses.revision().expect("revision");
        for rx in [&main_rx, &file_rx] {
            assert_eq!(responses_until(rx, revision)["epoch_count"], json!(2));
        }

        // A delete, then a clear.
        let rows = responses.query("QNAA", 10).expect("query");
        responses
            .delete_epoch("XQ", "QNAA", "00", "HHZ", rows[0].start_ms)
            .expect("delete");
        let revision = responses.revision().expect("revision");
        for rx in [&main_rx, &file_rx] {
            assert_eq!(responses_until(rx, revision)["epoch_count"], json!(1));
        }
        responses.clear().expect("clear");
        let revision = responses.revision().expect("revision");
        for rx in [&main_rx, &file_rx] {
            let summary = responses_until(rx, revision);
            assert_eq!(summary["epoch_count"], json!(0));
            assert_eq!(summary["last_import"], Value::Null);
        }

        // Retained in every shell and in a window opened later; an older
        // summary published late never replaces it.
        assert_eq!(retained_responses(&hub.live), Some((revision, 0)));
        assert_eq!(retained_responses(&file), Some((revision, 0)));
        let (_, later) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(retained_responses(&later), Some((revision, 0)));
        let stale =
            crate::notice::responses_notice(&qn_engine::ResponseInventorySummary::default(), 1);
        publish_notice(&later, stale);
        assert_eq!(retained_responses(&later), Some((revision, 0)));

        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }
    /// The `responses` notices a page gets until the one at `revision`:
    /// their revisions (never going back) and the last summary; then the
    /// `stations` notice of the engine's refresh, as [`responses_until`].
    fn revisions_until(rx: &mpsc::Receiver<Value>, revision: u64) -> (Vec<u64>, Value) {
        let mut seen = Vec::new();
        let summary = loop {
            let notice = rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("no responses notice at revision {revision}"));
            if notice["type"] != json!("responses") {
                continue;
            }
            let got = notice["revision"].as_u64().expect("revision");
            if let Some(last) = seen.last() {
                assert!(got >= *last, "revision {got} after {last}");
            }
            seen.push(got);
            if got == revision {
                break notice["summary"].clone();
            }
            assert!(got < revision, "revision {got} came before {revision}");
        };
        loop {
            let notice = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("the engine refreshed its stations");
            if notice["type"] == json!("stations") {
                return (seen, summary);
            }
        }
    }

    /// A temporary import, delete, clear or save, from any window, reaches
    /// every window as a `responses` notice and every engine as
    /// `RefreshResponses`, exactly like a saved-store change; the notice's
    /// revision (the sum of both stores') never goes back across writes to
    /// the two stores, so no window drops a newer summary as stale. The
    /// saved store is never written by a temporary change.
    #[test]
    fn temporary_responses_reach_every_window_with_growing_revisions() {
        let live =
            Arc::new(Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("live starts"));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None);
        let shared = Arc::clone(&hub.shared);
        let (label, file) = hub.create_manual_shell().expect("manual starts");
        let (main_page, main_rx) = page_channel();
        let (file_page, file_rx) = page_channel();
        hub.live
            .subscribe_events("main", main_page)
            .expect("main subscribes");
        file.subscribe_events(&label, file_page)
            .expect("manual subscribes");

        let dir = temp_dir("hub-temp-responses");
        let write = |sta: &str| {
            let path = dir.join(format!("{sta}.xml"));
            std::fs::write(
                &path,
                format!(
                    r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="XQ"><Station code="{sta}">
    <Channel code="HHZ" locationCode="00" startDate="2020-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>4.2E8</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#
                ),
            )
            .expect("write");
            path
        };
        let revision = || shared.responses_summary_with_revision().1;
        let mut seen: Vec<u64> = Vec::new();
        let mut expect = |want: u64, check: &dyn Fn(&Value)| {
            for (n, rx) in [&main_rx, &file_rx].into_iter().enumerate() {
                let (revisions, summary) = revisions_until(rx, want);
                check(&summary);
                if n == 0 {
                    seen.extend(revisions);
                }
            }
        };

        // A temporary import, as the dialog's "Use for now" makes it.
        shared
            .temporary_responses
            .import_paths(&[write("QNTA")])
            .expect("temporary import");
        let saved_revision = shared.responses.revision().expect("revision");
        expect(revision(), &|summary| {
            assert_eq!(summary["epoch_count"], json!(0));
            assert_eq!(summary["temporary_epoch_count"], json!(1));
            assert_eq!(summary["temporary_last_import"]["added"], json!(1));
            assert_eq!(summary["last_import"], Value::Null);
        });
        assert_eq!(
            shared.responses.revision().expect("revision"),
            saved_revision,
            "the saved store was not written"
        );

        // A saved import in between: the sum keeps growing.
        shared
            .responses
            .import_paths(&[write("QNSV")])
            .expect("saved import");
        expect(revision(), &|summary| {
            assert_eq!(summary["epoch_count"], json!(1));
            assert_eq!(summary["temporary_epoch_count"], json!(1));
        });

        // Save the temporary epoch: one write to each store.
        let row = &shared.temporary_responses.query("QNTA", 10).expect("query")[0];
        assert!(row.temporary);
        shared
            .temporary_responses
            .promote_epoch_into(&shared.responses, "XQ", "QNTA", "00", "HHZ", row.start_ms)
            .expect("save");
        expect(revision(), &|summary| {
            assert_eq!(summary["epoch_count"], json!(2));
            assert_eq!(summary["temporary_epoch_count"], json!(0));
        });

        // Another temporary import, a delete, then an import and a clear.
        shared
            .temporary_responses
            .import_paths(&[write("QNTB")])
            .expect("temporary import");
        expect(revision(), &|summary| {
            assert_eq!(summary["temporary_epoch_count"], json!(1));
        });
        let row = &shared.temporary_responses.query("QNTB", 10).expect("query")[0];
        shared
            .temporary_responses
            .delete_epoch("XQ", "QNTB", "00", "HHZ", row.start_ms)
            .expect("delete");
        expect(revision(), &|summary| {
            assert_eq!(summary["temporary_epoch_count"], json!(0));
        });
        shared
            .temporary_responses
            .import_paths(&[write("QNTC")])
            .expect("temporary import");
        shared.temporary_responses.clear().expect("clear");
        let last = revision();
        expect(last, &|summary| {
            assert_eq!(summary["epoch_count"], json!(2));
            assert_eq!(summary["temporary_epoch_count"], json!(0));
            assert_eq!(summary["temporary_last_import"], Value::Null);
        });
        assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]), "{seen:?}");

        // Retained everywhere at the sum; a summary read from the saved
        // store alone is older and never replaces it.
        assert_eq!(retained_responses(&hub.live), Some((last, 2)));
        assert_eq!(retained_responses(&file), Some((last, 2)));
        let (_, later) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(retained_responses(&later), Some((last, 2)));
        let (alone, alone_revision) = shared.responses.summary_with_revision();
        assert!(alone_revision < last);
        publish_notice(
            &later,
            crate::notice::responses_notice(&alone, alone_revision),
        );
        assert_eq!(retained_responses(&later), Some((last, 2)));

        let _ = std::fs::remove_dir_all(&dir);
        hub.shutdown_all();
    }
}
