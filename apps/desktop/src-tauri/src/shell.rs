//! One engine with its clock, the page channels and the retained notices.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use qn_engine::{
    Engine, EngineClock, EngineCommand, EngineConfig, EngineHandle, SourceConfig, decode_frame,
};
use qn_net::{DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, FALLBACK_NTP, NetClock, NetClockHandle};
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::lock;
use crate::modes::{Mode, SMOKE_DONE, SMOKE_FRAME, bridge_override, smoke_ok};
use crate::notice::{is_helicorder_window, publish_frame, retained_notices};

pub(crate) struct Shell {
    pub(crate) engine: EngineHandle,
    pub(crate) clock: Mutex<Option<NetClockHandle>>,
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
    pub(crate) received: AtomicU64,
    pub(crate) drawn: AtomicU64,
    pub(crate) forwarder: Mutex<Option<JoinHandle<()>>>,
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

impl Shell {
    pub(crate) fn start(
        mode: Mode,
        data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let (clock_handle, clock) = match mode {
            Mode::Smoke | Mode::Manual => {
                let clock: Arc<dyn EngineClock> = NetClock::system();
                (None, clock)
            }
            Mode::Normal | Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck => {
                let ntp = bridge_override("QN_NTP_SERVER");
                let handle = NetClock::spawn_with_fallbacks(
                    ntp.as_deref().unwrap_or(EXPTECH_NTP),
                    [FALLBACK_NTP.to_string()],
                    DEFAULT_SYNC_INTERVAL,
                );
                let clock: Arc<dyn EngineClock> = handle.clock.clone();
                (Some(handle), clock)
            }
        };
        let mut config = EngineConfig {
            data_dir,
            events_dir: events_dir.clone(),
            offline: mode == Mode::Manual,
            auto_build_tables3d: !matches!(mode, Mode::Smoke | Mode::Record | Mode::Eventcheck),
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
        // Headless CLI modes have no frontend to supply saved source configs,
        // so connect the default Taiwan feed immediately. In `Mode::Normal`
        // (desktop UI), the frontend calls `connect_sources` once on mount
        // with the user's persisted sources, avoiding a duplicate SeedLink
        // connection / `INFO STREAMS` round-trip at startup.
        if matches!(mode, Mode::Realcheck(_) | Mode::Record | Mode::Eventcheck) {
            engine
                .send(EngineCommand::Connect(SourceConfig::taiwan()))
                .map_err(|err| err.to_string())?;
        }
        let shell = Self {
            engine,
            clock: Mutex::new(clock_handle),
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
            saved_notice: Mutex::new(None),
            monitor_notice: Mutex::new(None),
            auto_events_notice: Mutex::new(None),
            monitor_picks_notice: Mutex::new(None),
            monitor_circles_notice: Mutex::new(None),
            mseed_notice: Mutex::new(None),
            history_notice: Mutex::new(None),
            qc_notice: Mutex::new(None),
            received: AtomicU64::new(0),
            drawn: AtomicU64::new(0),
            forwarder: Mutex::new(None),
            events_dir,
            mode,
            stop: Arc::new(AtomicBool::new(false)),
        };
        Ok(shell)
    }

    /// Snapshot of stations currently known to this shell (for offline MiniSEED
    /// windows to inherit live FDSN coordinates and sensitivities).
    pub(crate) fn stations_snapshot(&self) -> Vec<qn_core::Station> {
        lock(&self.stations_notice)
            .as_ref()
            .and_then(|v| v.get("stations"))
            .and_then(|s| serde_json::from_value(s.clone()).ok())
            .unwrap_or_default()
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
        Ok(())
    }

    pub(crate) fn unsubscribe_window(&self, label: &str) {
        lock(&self.frames).remove(label);
        lock(&self.notices).remove(label);
        lock(&self.last_heli_frames).remove(label);
    }

    #[cfg_attr(not(feature = "bridge"), allow(dead_code))]
    pub(crate) fn set_output(&self, sink: Option<OutputSink>) {
        *lock(&self.output) = sink;
    }

    pub(crate) fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.engine.shutdown();
        if let Some(clock) = lock(&self.clock).take() {
            clock.stop();
        }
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
