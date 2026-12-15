//! The live shell and the manual-window shells, routed by window label.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use qn_engine::{
    DataSourceConfig, EngineCommand, HistoryFallbackSource, HistoryFetchTarget, SourceProtocol,
};

use crate::intents::MonitorCommand;
use crate::lock;
use crate::modes::Mode;
use crate::notice::{HELICORDER_VIEWPORT, spawn_forwarder};
use crate::shell::Shell;

/// Manages the live streaming shell (`main` window) alongside any number of
/// independent offline MiniSEED file-mode windows (`file-*`), so real-time
/// monitoring stays running in the background while analyzing files.
pub(crate) struct ShellHub {
    pub(crate) live: Arc<Shell>,
    files: Mutex<HashMap<String, Arc<Shell>>>,
    /// Maps each standalone helicorder window label (`helicorder-<n>`) to its
    /// backing owner window label (`main` or `manual-<m>`).
    heli_parents: Mutex<HashMap<String, String>>,
    /// Cache directory (FDSN / global catalog caches).
    data_dir: Option<PathBuf>,
    /// Persistent app data directory storing `responses.db`.
    app_data_dir: Option<PathBuf>,
    events_dir: Option<PathBuf>,
    next_file: AtomicU64,
    next_heli: AtomicU64,
    next_analysis: AtomicU64,
}

impl ShellHub {
    pub(crate) fn new(
        live: Arc<Shell>,
        data_dir: Option<PathBuf>,
        app_data_dir: Option<PathBuf>,
        events_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            live,
            files: Mutex::new(HashMap::new()),
            heli_parents: Mutex::new(HashMap::new()),
            data_dir,
            app_data_dir,
            events_dir,
            next_file: AtomicU64::new(1),
            next_heli: AtomicU64::new(1),
            next_analysis: AtomicU64::new(1),
        }
    }

    fn responses_storage_dir(&self) -> Result<PathBuf, String> {
        self.app_data_dir
            .clone()
            .or_else(|| self.data_dir.clone())
            .or_else(|| self.events_dir.clone())
            .ok_or_else(|| "responses storage directory is not configured".to_string())
    }

    pub(crate) fn responses_db_path(&self) -> Result<PathBuf, String> {
        self.responses_storage_dir()
            .map(|d| d.join(qn_engine::RESPONSES_DB_FILENAME))
    }

    pub(crate) fn refresh_responses_all(&self, clear_missing: bool) {
        let _ = self
            .live
            .send(EngineCommand::RefreshResponses { clear_missing });
        let shells: Vec<Arc<Shell>> = lock(&self.files).values().cloned().collect();
        for shell in shells {
            let _ = shell.send(EngineCommand::RefreshResponses { clear_missing });
        }
    }

    pub(crate) fn register_analysis(&self, caller_label: &str) -> Result<(String, String), String> {
        let owner = self.owner_for(caller_label);
        let _ = self.shell_for(&owner)?;
        let seq = self.next_analysis.fetch_add(1, Ordering::SeqCst);
        let label = format!("analysis-{seq}");
        lock(&self.heli_parents).insert(label.clone(), owner.clone());
        Ok((label, owner))
    }

    fn owner_for(&self, label: &str) -> String {
        if label == "main" {
            return "main".to_string();
        }
        if let Some(parent) = lock(&self.heli_parents).get(label).cloned() {
            return parent;
        }
        label.to_string()
    }

    pub(crate) fn register_helicorder(
        &self,
        caller_label: &str,
    ) -> Result<(String, String), String> {
        let owner = self.owner_for(caller_label);
        let _ = self.shell_for(&owner)?;
        let seq = self.next_heli.fetch_add(1, Ordering::SeqCst);
        let heli_label = format!("{HELICORDER_VIEWPORT}-{seq}");
        lock(&self.heli_parents).insert(heli_label.clone(), owner.clone());
        Ok((heli_label, owner))
    }

    pub(crate) fn unregister_helicorder(&self, label: &str) {
        lock(&self.heli_parents).remove(label);
    }

    pub(crate) fn take_child_helicorders(&self, owner: &str) -> Vec<String> {
        let mut map = lock(&self.heli_parents);
        let children: Vec<String> = map
            .iter()
            .filter(|(_, v)| v.as_str() == owner)
            .map(|(k, _)| k.clone())
            .collect();
        for child in &children {
            map.remove(child);
        }
        children
    }

    pub(crate) fn shell_for(&self, label: &str) -> Result<Arc<Shell>, String> {
        if label == "main" || label == HELICORDER_VIEWPORT {
            return Ok(Arc::clone(&self.live));
        }
        if let Some(parent) = lock(&self.heli_parents).get(label).cloned() {
            if parent == "main" {
                return Ok(Arc::clone(&self.live));
            }
            return lock(&self.files)
                .get(&parent)
                .cloned()
                .ok_or_else(|| format!("unknown window {label}"));
        }
        lock(&self.files)
            .get(label)
            .cloned()
            .ok_or_else(|| format!("unknown window {label}"))
    }

    /// The live shell: the streaming engine, the auto monitor and the NTP clock.
    pub(crate) fn live(&self) -> Arc<Shell> {
        Arc::clone(&self.live)
    }

    /// The live shell, for a command from window `caller` that changes
    /// app-wide state: sources, the auto monitor, the NTP server. These reach
    /// the live engine whichever window sends them (STATE.md D1-D3); a manual
    /// window's engine is offline and has no clock. `caller` must still be a
    /// known window.
    fn live_for(&self, caller: &str) -> Result<Arc<Shell>, String> {
        let _ = self.shell_for(caller)?;
        Ok(self.live())
    }

    pub(crate) fn connect_sources(
        &self,
        caller: &str,
        sources: Vec<DataSourceConfig>,
        refresh: bool,
    ) -> Result<(), String> {
        self.live_for(caller)?.connect_sources(sources, refresh)
    }

    pub(crate) fn refresh_source_fdsn(&self, caller: &str, id: String) -> Result<(), String> {
        self.live_for(caller)?.refresh_source_fdsn(id)
    }

    pub(crate) fn disconnect(&self, caller: &str) -> Result<(), String> {
        self.live_for(caller)?.disconnect()
    }

    pub(crate) fn set_ntp_server(&self, caller: &str, host: &str) -> Result<(), String> {
        self.live_for(caller)?.set_ntp_server(host)
    }

    /// `monitor_replay` stays bridge-only: the windowed app gets an error.
    pub(crate) fn monitor_command(&self, caller: &str, cmd: MonitorCommand) -> Result<(), String> {
        self.live_for(caller)?.monitor_command(cmd, false)
    }

    pub(crate) fn create_manual_shell(&self) -> Result<(String, Arc<Shell>), String> {
        let seq = self.next_file.fetch_add(1, Ordering::SeqCst);
        let label = format!("manual-{seq}");
        let shell = Arc::new(Shell::start(
            Mode::Manual,
            self.data_dir.clone(),
            self.events_dir.clone(),
        )?);
        spawn_forwarder(&shell);
        lock(&self.files).insert(label.clone(), Arc::clone(&shell));
        Ok((label, shell))
    }

    pub(crate) fn remove_file_shell(&self, label: &str) {
        if let Some(shell) = lock(&self.files).remove(label) {
            shell.shutdown();
        }
    }

    pub(crate) fn import_mseed_paths(
        &self,
        label: &str,
        paths: Vec<PathBuf>,
        append: bool,
    ) -> Result<usize, String> {
        let shell = self.shell_for(label)?;
        let fallback = self.live.stations_snapshot();
        shell.load_mseed(paths, append, fallback)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fetch_history(
        &self,
        label: &str,
        fdsn_url: Option<String>,
        protocol: Option<SourceProtocol>,
        filter: Option<String>,
        t0: f64,
        t1: f64,
        targets: Vec<HistoryFetchTarget>,
        fallback_sources: Vec<HistoryFallbackSource>,
    ) -> Result<(), String> {
        let shell = self.shell_for(label)?;
        let fallback = self.live.stations_snapshot();
        shell.fetch_history(
            fdsn_url,
            protocol,
            filter,
            t0,
            t1,
            targets,
            fallback_sources,
            fallback,
        )
    }

    pub(crate) fn shutdown_all(&self) {
        let files: Vec<Arc<Shell>> = lock(&self.files).drain().map(|(_, s)| s).collect();
        for shell in files {
            shell.shutdown();
        }
        self.live.shutdown();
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

    use qn_core::Nslc;
    use qn_engine::{LinkPhase, MonitorSettings};
    use qn_net::NetClock;
    use serde_json::{Value, json};

    use crate::notice::ntp_json;
    use crate::notice::tests::{NtpProbe, shell_with};

    #[test]
    fn shell_hub_isolates_live_and_file_windows() {
        let live = Arc::new(Shell::start(Mode::Smoke, None, None).expect("live starts"));
        let hub = ShellHub::new(live, None, None, None);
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
        lock(&shell.monitor_notice)
            .as_ref()
            .map_or(Value::Null, |notice| notice["monitor"][field].clone())
    }

    #[test]
    fn file_windows_send_source_monitor_and_ntp_commands_to_the_live_shell() {
        let first = NtpProbe::spawn();
        let second = NtpProbe::spawn();
        let handle = NetClock::spawn(first.addr.clone(), Duration::from_secs(3_600));
        let clock = Arc::clone(&handle.clock);
        let live = Arc::new(shell_with(Mode::Normal, Some(handle)));
        spawn_forwarder(&live);
        let hub = ShellHub::new(live, None, None, None);
        let (from, manual) = hub.create_manual_shell().expect("manual starts");
        assert_eq!(from, "manual-1");

        let (fdsn, station_queries) = fdsn_stub();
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
            "fdsn": fdsn,
            "streams": streams,
        }))
        .expect("source config");

        // Sources → Apply.
        hub.connect_sources(&from, vec![source], false)
            .expect("connect_sources");
        let now = hub.live().engine.inspect().expect("live inspect");
        assert_eq!(now.source, "P1 local");
        assert_eq!(now.subscribed, streams);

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

        // Refreshing a source's FDSN metadata queries the live source again.
        wait_for("the live source's station query", || {
            station_queries.load(Ordering::SeqCst) >= 1
        });
        let before = station_queries.load(Ordering::SeqCst);
        hub.refresh_source_fdsn(&from, "p1".into())
            .expect("refresh_source_fdsn");
        wait_for("the refreshed station query", || {
            station_queries.load(Ordering::SeqCst) > before
        });

        // NTP: the live clock switches; the manual shell has none.
        hub.set_ntp_server(&from, &second.addr)
            .expect("set_ntp_server");
        assert_eq!(clock.status().server, second.addr);
        assert_eq!(ntp_json(&manual)["server"], json!(""));

        // Disconnect.
        hub.disconnect(&from).expect("disconnect");
        let now = hub.live().engine.inspect().expect("live inspect");
        assert_eq!(now.source, "");
        assert_eq!(now.phase, LinkPhase::Disconnected);
        assert!(now.subscribed.is_empty());

        // None of it reached the manual engine.
        let untouched = manual.engine.inspect().expect("manual inspect");
        assert_eq!(untouched.source, "");
        assert!(untouched.subscribed.is_empty());
        assert!(
            lock(&manual.monitor_notice).is_none(),
            "a monitor command reached the manual engine"
        );

        hub.shutdown_all();
    }
}
