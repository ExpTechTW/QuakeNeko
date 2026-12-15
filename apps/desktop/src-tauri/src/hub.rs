//! The live shell and the manual-window shells, routed by window label.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use qn_engine::{EngineCommand, HistoryFallbackSource, HistoryFetchTarget, SourceProtocol};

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
}
