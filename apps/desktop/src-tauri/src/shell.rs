//! One engine on the shared clock, the page channels and the retained notices.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use qn_engine::{
    Engine, EngineCommand, EngineConfig, EngineHandle, HeldFrame, SharedState, decode_frame,
};
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::hub::ShellHub;
use crate::lock;
use crate::modes::{Mode, SMOKE_DONE, SMOKE_FRAME, bridge_override, smoke_ok};
use crate::notice::{
    MAIN_VIEWPORT, Pages, Retained, draws, is_helicorder_window, publish_frame, send_notice,
};

pub(crate) struct Shell {
    pub(crate) engine: EngineHandle,
    /// The process's one store, settings and NTP clock, shared by every shell
    /// (docs/STATE.md, "Shared state"). Manual windows read the same clock as `main`.
    pub(crate) shared: Arc<SharedState>,
    /// Each page's frame channel.
    pub(crate) frames: Mutex<Pages>,
    /// Each page's notice channel. A notice reaches it as JSON text
    /// ([`crate::notice::send_notice`]). Every notice is stored and sent
    /// under this lock ([`Pages`]).
    pub(crate) notices: Mutex<Pages>,
    /// The latest frame of each viewport, by viewport id, for a page that
    /// subscribes later and for the checks ([`Self::held_frame`]).
    pub(crate) held: Mutex<HashMap<String, HeldFrame>>,
    /// The latest notice of any kind but an alert. A page that subscribes
    /// gets it after the retained ones.
    pub(crate) last_notice: Mutex<Option<Arc<Value>>>,
    /// The latest notice of each retained kind ([`crate::notice::RETAINED`]).
    pub(crate) retained: Mutex<Retained>,
    /// Notices for one window that had no page subscribed when they were
    /// handed over ([`Self::hand_off`]), by window label: sent once when
    /// that page subscribes.
    pub(crate) handoffs: Mutex<HashMap<String, Vec<Value>>>,
    /// Since when a page has not taken a question ([`Self::ask`]), by window
    /// label.
    pub(crate) unheard: Mutex<HashMap<String, Instant>>,
    pub(crate) received: AtomicU64,
    pub(crate) drawn: AtomicU64,
    /// The hub this shell belongs to, once it is listed there: app-wide
    /// notices from its engine go to every shell of it
    /// ([`crate::notice::spawn_forwarder`]).
    pub(crate) hub: Mutex<Weak<ShellHub>>,
    pub(crate) events_dir: Option<PathBuf>,
    pub(crate) mode: Mode,
    pub(crate) stop: AtomicBool,
    /// Runs once inside the next [`Self::subscribe_events`], after the
    /// replay is read and before it is sent, under the pages' lock: a test
    /// publishes from another thread there.
    #[cfg(test)]
    pub(crate) subscribe_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// How long a page may take to say that it took a question. Only another
/// request to close after that goes on without an answer: the user asked
/// twice, and the page showed nothing in between.
pub(crate) const PAGE_PATIENCE: Duration = Duration::from_secs(3);

/// Whether the engine runs its startup steps (docs/STATE.md, "Startup") and so
/// connects the saved sources: only the desktop app's live engine does, at
/// once from the store's values. Manual windows are offline, the smoke
/// check stays offline, and the other headless checks connect their own
/// feed.
fn startup_steps(mode: Mode) -> bool {
    mode == Mode::Normal
}

impl Shell {
    /// Start one engine on the shared clock. Every shell of the process gets
    /// the same `shared` (docs/STATE.md, "The clock": manual windows used to run on
    /// the system clock).
    pub(crate) fn start(
        mode: Mode,
        shared: Arc<SharedState>,
        data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let clock = shared.clock();
        let mut config = EngineConfig {
            data_dir,
            events_dir: events_dir.clone(),
            offline: mode == Mode::Manual,
            auto_build_tables3d: !matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck),
            tsunami_downloads: mode == Mode::Normal,
            shared: Some(Arc::clone(&shared)),
            startup_steps: startup_steps(mode),
            ..EngineConfig::default()
        };
        if matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck) {
            // Smoke stays offline. Record and eventcheck read waveforms from
            // EarthScope and do not call the USGS catalogue. Manual keeps USGS catalogue enabled.
            config.catalog_url = Some("http://127.0.0.1:1".into());
            // Nor do they post to Discord.
            config.discord_api_base = Some("http://127.0.0.1:1".into());
        }
        if let Some(url) = bridge_override("QN_CATALOG_URL") {
            config.catalog_url = Some(url);
        }
        if let Some(url) = bridge_override("QN_DISCORD_API_BASE") {
            config.discord_api_base = Some(url);
        }
        if let Some(url) = bridge_override("QN_SYNGINE_URL") {
            config.syngine_url = Some(url);
        }
        let engine = Engine::spawn(config, clock);
        // Headless CLI modes connect the default Taiwan feed immediately: the
        // first built-in source, EarthScope with Taiwan discovery (never the
        // ExpTech one). In `Mode::Normal` (desktop UI) the engine connects
        // the saved sources itself when it starts (see `startup_steps`).
        if matches!(mode, Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck) {
            engine
                .send(EngineCommand::ConnectSources(vec![
                    qn_engine::sources::earthscope_source(),
                ]))
                .map_err(|err| err.to_string())?;
        }
        Ok(Self::new(engine, shared, events_dir, mode))
    }

    /// A shell around `engine`, with no page, frame or notice yet.
    pub(crate) fn new(
        engine: EngineHandle,
        shared: Arc<SharedState>,
        events_dir: Option<PathBuf>,
        mode: Mode,
    ) -> Self {
        Self {
            engine,
            shared,
            frames: Mutex::new(HashMap::new()),
            notices: Mutex::new(HashMap::new()),
            unheard: Mutex::new(HashMap::new()),
            held: Mutex::new(HashMap::new()),
            last_notice: Mutex::new(None),
            retained: Mutex::new(Retained::default()),
            handoffs: Mutex::new(HashMap::new()),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            hub: Mutex::new(Weak::new()),
            events_dir,
            mode,
            stop: AtomicBool::new(false),
            #[cfg(test)]
            subscribe_hook: Mutex::new(None),
        }
    }

    /// The latest notice of `kind`, if it is a retained kind and one came.
    pub(crate) fn retained_notice(&self, kind: &str) -> Option<Arc<Value>> {
        lock(&self.retained).get(kind).cloned()
    }

    /// The latest frame of `viewport`, whole, if one came.
    pub(crate) fn held_frame(&self, viewport: &str) -> Option<Vec<u8>> {
        lock(&self.held).get(viewport).map(HeldFrame::to_bytes)
    }

    pub(crate) fn frame_drawn(&self, app: Option<&tauri::AppHandle>) {
        self.drawn.fetch_add(1, Ordering::Relaxed);
        if self.mode == Mode::Smoke && !SMOKE_DONE.swap(true, Ordering::SeqCst) {
            let code = if smoke_ok(qn_engine::version()) { 0 } else { 1 };
            if let Some(app) = app {
                app.exit(code);
            }
        }
    }

    pub(crate) fn subscribe_frames(
        &self,
        label: &str,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<(), String> {
        // Registered and replayed under the pages' lock, so a frame published
        // meanwhile follows the replay.
        let mut pages = lock(&self.frames);
        pages.insert(label.to_string(), channel.clone());
        if self.mode == Mode::Smoke {
            drop(pages);
            decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
            publish_frame(self, SMOKE_FRAME.to_vec());
            return Ok(());
        }
        for (viewport, held) in lock(&self.held).iter() {
            let shown = viewport == MAIN_VIEWPORT || is_helicorder_window(viewport);
            if shown && draws(label, viewport) {
                let _sent = channel.send(InvokeResponseBody::Raw(held.to_bytes()));
            }
        }
        Ok(())
    }

    pub(crate) fn subscribe_events(
        &self,
        label: &str,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<(), String> {
        // Registered and replayed under the pages' lock ([`Pages`]): no
        // notice is stored or sent between, so the page gets the replay
        // first, whole, then every later notice in order.
        let mut pages = lock(&self.notices);
        pages.insert(label.to_string(), channel.clone());
        lock(&self.unheard).remove(label);
        let replay = lock(&self.retained).in_order();
        #[cfg(test)]
        if let Some(hook) = lock(&self.subscribe_hook).take() {
            hook();
        }
        for notice in &replay {
            let _sent = send_notice(&channel, notice);
        }
        // Once only: the page counts each `problem` it gets.
        let last = lock(&self.last_notice).clone();
        if let Some(last) = last
            && !replay.iter().any(|sent| Arc::ptr_eq(sent, &last))
        {
            let _sent = send_notice(&channel, &last);
        }
        let handoffs = lock(&self.handoffs).remove(label);
        for notice in handoffs.iter().flatten() {
            let _sent = send_notice(&channel, notice);
        }
        drop(pages);
        Ok(())
    }

    /// Sends `notice` to window `label`'s page only: not retained, not the
    /// last notice, so no other page and no later subscription gets it (a
    /// review hand-off, `review::EventRef::notice`, or a new tab of the
    /// tsunami window). A page not subscribed yet, such as one still loading,
    /// gets it once when it subscribes: every tab, but only the last review,
    /// since a desk shows one event.
    pub(crate) fn hand_off(&self, label: &str, notice: Value) {
        // Under the pages' lock ([`Pages`]), so a subscription either finds
        // it kept or was there to take it directly, after its replay.
        let pages = lock(&self.notices);
        let sent = pages
            .get(label)
            .is_some_and(|channel| send_notice(channel, &notice).is_ok());
        if !sent {
            let mut handoffs = lock(&self.handoffs);
            let waiting = handoffs.entry(label.to_string()).or_default();
            if notice["type"] == "review" {
                waiting.clear();
            }
            waiting.push(notice);
        }
    }

    /// Sends the question `notice` to window `label`'s page only, which says
    /// that it took it through [`Self::heard`]. False when nobody can
    /// answer: no page listens, or it has not taken an earlier question for
    /// [`PAGE_PATIENCE`], as one that crashed or hangs.
    pub(crate) fn ask(&self, label: &str, notice: &Value) -> bool {
        let pages = lock(&self.notices);
        let mut unheard = lock(&self.unheard);
        if unheard
            .get(label)
            .is_some_and(|since| since.elapsed() > PAGE_PATIENCE)
        {
            log::warn!("{label}: the page takes no question");
            return false;
        }
        let sent = pages
            .get(label)
            .is_some_and(|channel| send_notice(channel, notice).is_ok());
        if sent {
            unheard
                .entry(label.to_string())
                .or_insert_with(Instant::now);
        }
        sent
    }

    /// Window `label`'s page took the question ([`Self::ask`]).
    pub(crate) fn heard(&self, label: &str) {
        lock(&self.unheard).remove(label);
    }

    pub(crate) fn unsubscribe_window(&self, label: &str) {
        lock(&self.frames).remove(label);
        lock(&self.notices).remove(label);
        if is_helicorder_window(label) {
            lock(&self.held).remove(label);
        }
        lock(&self.handoffs).remove(label);
        lock(&self.unheard).remove(label);
    }

    /// Stop this shell's engine. The shared clock keeps running for the
    /// other shells: [`crate::hub::ShellHub::shutdown_all`] stops it.
    pub(crate) fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.engine.shutdown();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::tests::{page_channel, smoke_shared};

    /// A page still loading gets every tab it was handed, and of the reviews
    /// only the last.
    #[test]
    fn every_tab_waits_for_the_page_and_only_the_last_review() {
        let shell = Shell::start(Mode::Smoke, smoke_shared(), None, None).expect("shell starts");
        let tab = |n: u32| serde_json::json!({"type": "tsunami_tab", "request": n});
        let review = |n: u32| serde_json::json!({"type": "review", "event": n});
        shell.hand_off("tsunami", tab(1));
        shell.hand_off("tsunami", tab(2));
        shell.hand_off("manual-1", review(1));
        shell.hand_off("manual-1", review(2));
        let handed = |label: &str, kind: &str| -> Vec<Value> {
            let (page, rx) = page_channel();
            shell.subscribe_events(label, page).expect("subscribe");
            rx.try_iter().filter(|n| n["type"] == kind).collect()
        };
        assert_eq!(handed("tsunami", "tsunami_tab"), [tab(1), tab(2)]);
        assert_eq!(handed("manual-1", "review"), [review(2)]);
        assert!(handed("tsunami", "tsunami_tab").is_empty(), "once only");
        shell.shutdown();
    }

    #[test]
    fn only_the_desktop_live_engine_connects_the_saved_sources() {
        assert!(startup_steps(Mode::Normal));
        for mode in [
            Mode::Manual,
            Mode::Smoke,
            Mode::Realcheck(5),
            Mode::Record,
            Mode::Eventcheck,
        ] {
            assert!(!startup_steps(mode), "{mode:?}");
        }
    }
}
