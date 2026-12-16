//! One engine on the shared clock, the page channels and the retained notices.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;

use qn_engine::{Engine, EngineCommand, EngineConfig, EngineHandle, SharedState, decode_frame};
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::hub::ShellHub;
use crate::lock;
use crate::modes::{Mode, SMOKE_DONE, SMOKE_FRAME, bridge_override, smoke_ok};
use crate::notice::{is_helicorder_window, publish_frame, retained_notices};

pub(crate) struct Shell {
    pub(crate) engine: EngineHandle,
    /// The process's one store, settings and NTP clock, shared by every shell
    /// (docs/STATE.md 3.2). Manual windows read the same clock as `main`.
    pub(crate) shared: Arc<SharedState>,
    pub(crate) frames: Mutex<HashMap<String, Channel<InvokeResponseBody>>>,
    pub(crate) notices: Mutex<HashMap<String, Channel<Value>>>,
    /// Frames and notices for one bridge client. `None` in the windowed app.
    pub(crate) output: Mutex<Option<OutputSink>>,
    pub(crate) last_frame: Mutex<Vec<u8>>,
    pub(crate) last_heli_frames: Mutex<HashMap<String, Vec<u8>>>,
    pub(crate) frames_by_id: Mutex<HashMap<String, Vec<u8>>>,
    pub(crate) last_notice: Mutex<Option<Value>>,
    /// Latest `type: event` notice. Other notices overwrite [`Self::last_notice`].
    pub(crate) event_notice: Mutex<Option<Value>>,
    /// Latest station list. Auto-pick fails while this is still empty.
    pub(crate) stations_notice: Mutex<Option<Value>>,
    /// Latest problem notice, including a failed station-metadata fetch.
    pub(crate) problem_notice: Mutex<Option<Value>>,
    /// Latest status notice. Stats replace [`Self::last_notice`].
    #[cfg_attr(not(feature = "bridge"), allow(dead_code))]
    pub(crate) status_notice: Mutex<Option<Value>>,
    /// Latest per-source status list across all configured sources.
    pub(crate) sources_notice: Mutex<Option<Value>>,
    /// Latest catalogue. The first one usually arrives before the page subscribes.
    pub(crate) catalog_notice: Mutex<Option<Value>>,
    /// Latest settings view, published into every shell by the `qn-shared`
    /// thread. Never replaced by an older revision.
    pub(crate) config_notice: Mutex<Option<Value>>,
    /// Latest summary of the response epochs in the store, published into
    /// every shell by the `qn-shared` thread (P15). Never replaced by an
    /// older revision.
    pub(crate) responses_notice: Mutex<Option<Value>>,
    /// Latest event-folder listing, sent once at startup and after each save.
    pub(crate) saved_notice: Mutex<Option<Value>>,
    /// Latest auto monitor state. The first one is sent before the page subscribes.
    pub(crate) monitor_notice: Mutex<Option<Value>>,
    /// Latest automatic event list, sent at startup and on every change.
    pub(crate) auto_events_notice: Mutex<Option<Value>>,
    pub(crate) monitor_picks_notice: Mutex<Option<Value>>,
    pub(crate) monitor_circles_notice: Mutex<Option<Value>>,
    pub(crate) mseed_notice: Mutex<Option<Value>>,
    pub(crate) history_notice: Mutex<Option<Value>>,
    pub(crate) qc_notice: Mutex<Option<Value>>,
    /// A notice for one window that had no page subscribed when it was
    /// handed over ([`Self::hand_off`]), by window label: sent once when
    /// that page subscribes.
    pub(crate) handoffs: Mutex<HashMap<String, Value>>,
    pub(crate) received: AtomicU64,
    pub(crate) drawn: AtomicU64,
    pub(crate) forwarder: Mutex<Option<JoinHandle<()>>>,
    /// Shells that also get this shell's app-wide notices (`catalog`,
    /// `sources`, `status`): the manual windows' shells, on the live one
    /// (docs/STATE.md 3.2, D21).
    /// Empty on a manual shell.
    pub(crate) mirrors: Mutex<Vec<Weak<Shell>>>,
    /// The hub this shell belongs to, once it is listed there: hub-wide
    /// notices (`saved_events`) from its engine go to every shell of it.
    pub(crate) hub: Mutex<Weak<ShellHub>>,
    pub(crate) events_dir: Option<PathBuf>,
    pub(crate) mode: Mode,
    pub(crate) stop: Arc<AtomicBool>,
}

/// One frame or notice for a bridge client.
#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum OutputItem {
    Frame(Vec<u8>),
    Notice(Value),
}

/// Extra destination beside the two Tauri channels. Absent in the windowed app.
#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct OutputSink {
    pub(crate) tx: mpsc::Sender<OutputItem>,
}

#[cfg_attr(not(feature = "bridge"), allow(dead_code))]
impl OutputSink {
    pub(crate) fn new(tx: mpsc::Sender<OutputItem>) -> Self {
        Self { tx }
    }
}

/// Whether the engine runs its startup steps (docs/STATE.md P9–P11) and so
/// connects the saved sources: only the desktop app's live engine does, at
/// once from the store's values. Manual windows are offline, the smoke
/// check stays offline, and the other headless checks connect their own
/// feed.
fn startup_steps(mode: Mode) -> bool {
    mode == Mode::Normal
}

impl Shell {
    /// Start one engine on the shared clock. Every shell of the process gets
    /// the same `shared` (docs/STATE.md D14: manual windows used to run on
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
            shared: Some(Arc::clone(&shared)),
            startup_steps: startup_steps(mode),
            ..EngineConfig::default()
        };
        if matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck) {
            // Smoke stays offline. Record and eventcheck read waveforms from
            // EarthScope and do not call the USGS catalogue. Manual keeps USGS catalogue enabled.
            config.catalog_url = Some("http://127.0.0.1:1".into());
        }
        if let Some(url) = bridge_override("QN_CATALOG_URL") {
            config.catalog_url = Some(url);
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
        let shell = Self {
            engine,
            shared,
            frames: Mutex::new(HashMap::new()),
            notices: Mutex::new(HashMap::new()),
            output: Mutex::new(None),
            last_frame: Mutex::new(Vec::new()),
            last_heli_frames: Mutex::new(HashMap::new()),
            frames_by_id: Mutex::new(HashMap::new()),
            last_notice: Mutex::new(None),
            event_notice: Mutex::new(None),
            stations_notice: Mutex::new(None),
            problem_notice: Mutex::new(None),
            status_notice: Mutex::new(None),
            sources_notice: Mutex::new(None),
            catalog_notice: Mutex::new(None),
            config_notice: Mutex::new(None),
            responses_notice: Mutex::new(None),
            saved_notice: Mutex::new(None),
            monitor_notice: Mutex::new(None),
            auto_events_notice: Mutex::new(None),
            monitor_picks_notice: Mutex::new(None),
            monitor_circles_notice: Mutex::new(None),
            mseed_notice: Mutex::new(None),
            history_notice: Mutex::new(None),
            qc_notice: Mutex::new(None),
            handoffs: Mutex::new(HashMap::new()),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            forwarder: Mutex::new(None),
            mirrors: Mutex::new(Vec::new()),
            hub: Mutex::new(Weak::new()),
            events_dir,
            mode,
            stop: Arc::new(AtomicBool::new(false)),
        };
        Ok(shell)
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
        lock(&self.frames).insert(label.to_string(), channel.clone());
        if self.mode == Mode::Smoke {
            decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
            publish_frame(self, SMOKE_FRAME.to_vec(), true);
            return Ok(());
        }
        let pending = if is_helicorder_window(label) {
            lock(&self.last_heli_frames)
                .get(label)
                .cloned()
                .unwrap_or_default()
        } else {
            lock(&self.last_frame).clone()
        };
        if !pending.is_empty() {
            let _sent = channel.send(InvokeResponseBody::Raw(pending));
        }
        Ok(())
    }

    /// Same replay `subscribe_frames` runs after the channel is stored.
    #[cfg_attr(not(any(feature = "bridge", test)), allow(dead_code))]
    pub(crate) fn replay_frames(&self) {
        if self.mode == Mode::Smoke {
            decode_frame(SMOKE_FRAME).expect("smoke fixture decodes");
            publish_frame(self, SMOKE_FRAME.to_vec(), true);
            return;
        }
        let pending = lock(&self.last_frame).clone();
        if !pending.is_empty() {
            publish_frame(self, pending, false);
        }
        let pending_helis: Vec<Vec<u8>> = lock(&self.last_heli_frames).values().cloned().collect();
        for bytes in pending_helis {
            if !bytes.is_empty() {
                publish_frame(self, bytes, false);
            }
        }
    }

    pub(crate) fn subscribe_events(
        &self,
        label: &str,
        channel: Channel<Value>,
    ) -> Result<(), String> {
        lock(&self.notices).insert(label.to_string(), channel.clone());
        for notice in retained_notices(self) {
            let _sent = channel.send(notice);
        }
        if let Some(last) = lock(&self.last_notice).clone() {
            let _sent = channel.send(last);
        }
        let handoff = lock(&self.handoffs).remove(label);
        if let Some(notice) = handoff {
            let _sent = channel.send(notice);
        }
        Ok(())
    }

    /// Sends `notice` to window `label`'s page only: not retained, not the
    /// last notice, so no other page and no later subscription gets it (a
    /// review hand-off, `review::EventRef::notice`). A page not subscribed
    /// yet, such as one still loading, gets it once when it subscribes.
    pub(crate) fn hand_off(&self, label: &str, notice: Value) {
        let channel = {
            let channels = lock(&self.notices);
            match channels.get(label) {
                Some(channel) => channel.clone(),
                None => {
                    // Under the channels' lock, so a subscription either
                    // finds it or was there to take it directly.
                    lock(&self.handoffs).insert(label.to_string(), notice);
                    return;
                }
            }
        };
        if channel.send(notice.clone()).is_err() {
            lock(&self.handoffs).insert(label.to_string(), notice);
        }
    }

    pub(crate) fn unsubscribe_window(&self, label: &str) {
        lock(&self.frames).remove(label);
        lock(&self.notices).remove(label);
        lock(&self.last_heli_frames).remove(label);
        lock(&self.handoffs).remove(label);
    }

    #[cfg_attr(not(feature = "bridge"), allow(dead_code))]
    pub(crate) fn set_output(&self, sink: Option<OutputSink>) {
        *lock(&self.output) = sink;
    }

    /// Stop this shell's engine. The shared clock keeps running for the
    /// other shells: [`crate::hub::ShellHub::shutdown_all`] stops it.
    pub(crate) fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.engine.shutdown();
        // Detach the forwarder. Joining it here can deadlock: a channel send
        // waits for the webview, and this function runs on the webview thread.
        drop(lock(&self.forwarder).take());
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
