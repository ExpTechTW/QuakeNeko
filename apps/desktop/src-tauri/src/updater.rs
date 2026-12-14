//! Over-the-air updates: downloaded in the background whenever a newer build
//! exists, staged to disk, and applied at the next launch (or immediately when
//! the user clicks the restart-to-update button).
//!
//! Ported from TREM-Lite (`updater.rs`). Installing mid-session is avoided on
//! every platform: macOS replaces the app bundle, Windows hands off to NSIS and
//! exits, Linux `.deb` prompts for elevation. Staging to `app_cache_dir/update`
//! and verifying the minisign signature again before installing at launch keeps
//! live seismic monitoring uninterrupted until the user restarts or relaunches.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde::Serialize;
use tauri::async_runtime::Mutex;
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_updater::{UpdaterBuilder, UpdaterExt};

/// How often to check for updates in the background (600 s = 10 min).
const CHECK_EVERY: Duration = Duration::from_secs(600);

/// Maximum wait at launch to confirm a staged package is still the latest.
/// Keeps offline startups snappy while preserving the staged file for later.
const LAUNCH_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Snapshot update manifest: the newest snapshot's `latest.json`, served on
/// GitHub Pages by `pages.yml` after `release.yml` publishes a snapshot. Stable
/// releases (`v26.1`, …) use `tauri.conf.json`'s `releases/latest` endpoint,
/// which GitHub never points at a pre-release.
const SNAPSHOT_MANIFEST: &str = "https://exptechtw.github.io/QuakeNeko/updater/snapshot.json";

/// Left by [`mark_restart_hidden`] when the app restarts with the main window
/// hidden in the tray, so the restarted app stays in the tray too. Honoured only
/// this long, lest a crash before it is cleared hide the window from a later,
/// ordinary launch.
const HIDDEN_MARKER: &str = "restart-hidden";
const HIDDEN_MARKER_TTL: Duration = Duration::from_secs(120);

/// One check/download at a time so periodic timers and manual checks never race.
#[derive(Default)]
pub struct UpdaterState(Mutex<()>);

/// Result returned to the frontend when checking for updates.
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum CheckResult {
    UpToDate {
        current: String,
    },
    /// Downloaded (by this check or earlier) and ready to install on restart.
    Staged {
        version: String,
    },
}

#[derive(Clone, Serialize)]
pub struct Progress {
    downloaded: u64,
    total: Option<u64>,
}

fn staging_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_cache_dir()
        .map(|dir| dir.join("update"))
        .map_err(|e| e.to_string())
}

/// The `version` file is removed before writing `package` and written last so a
/// crash mid-write leaves an incomplete file that launch ignores.
fn staged_version(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("version"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn stage(dir: &Path, version: &str, bytes: &[u8]) -> Result<(), String> {
    let _ = std::fs::remove_file(dir.join("version"));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("package"), bytes).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("version"), version).map_err(|e| e.to_string())
}

/// Re-verifies the staged file's minisign signature before installing at launch.
fn verify(app: &AppHandle, bytes: &[u8], signature: &str) -> Result<(), String> {
    let pubkey = app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("pubkey"))
        .and_then(|key| key.as_str())
        .ok_or("no updater pubkey configured")?;
    verify_with(pubkey, bytes, signature)
}

fn verify_with(pubkey: &str, bytes: &[u8], signature: &str) -> Result<(), String> {
    let decode = |b64: &str| -> Result<String, String> {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| e.to_string())?;
        String::from_utf8(raw).map_err(|e| e.to_string())
    };
    let key = minisign_verify::PublicKey::decode(&decode(pubkey)?).map_err(|e| e.to_string())?;
    let sig = minisign_verify::Signature::decode(&decode(signature)?).map_err(|e| e.to_string())?;
    key.verify(bytes, &sig, true).map_err(|e| e.to_string())
}

async fn check_and_stage(
    app: &AppHandle,
    progress: impl Fn(u64, Option<u64>),
) -> Result<CheckResult, String> {
    let state = app.state::<UpdaterState>();
    let _guard = state.0.lock().await;

    let current = app.package_info().version.to_string();
    let checked = channel(app)?
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await;
    let update = match checked {
        Ok(update) => update,
        // Every endpoint answered, none with a manifest: nothing has been
        // published on this channel yet. Not an error to show anyone.
        Err(tauri_plugin_updater::Error::ReleaseNotFound) => {
            log::debug!("updater: nothing published on this channel yet");
            None
        }
        Err(e) => {
            log::warn!("updater: check failed: {e}");
            return Err(e.to_string());
        }
    };
    let Some(update) = update else {
        return Ok(CheckResult::UpToDate { current });
    };

    let dir = staging_dir(app)?;
    if staged_version(&dir).as_deref() == Some(update.version.as_str()) {
        let _ = app.emit("update-staged", &update.version);
        return Ok(CheckResult::Staged {
            version: update.version,
        });
    }

    log::info!(
        "updater: downloading {} (current {current})",
        update.version
    );
    let mut downloaded = 0u64;
    let bytes = update
        .download(
            |chunk, total| {
                downloaded += chunk as u64;
                progress(downloaded, total);
            },
            || {},
        )
        .await
        .map_err(|e| {
            log::warn!("updater: download {} failed: {e}", update.version);
            e.to_string()
        })?;
    stage(&dir, &update.version, &bytes)?;
    log::info!(
        "updater: staged {} ({} bytes); will apply on next launch",
        update.version,
        bytes.len()
    );

    let _ = app
        .notification()
        .builder()
        .title(format!(
            "QuakeNeko {} 已下載",
            crate::version::label(&update.version)
        ))
        .body("將在下次啟動時自動更新，也可點選工具列按鈕立即重新啟動。")
        .show();

    let _ = app.emit("update-staged", &update.version);
    Ok(CheckResult::Staged {
        version: update.version,
    })
}

/// Installs the staged package from an earlier session if it is still the
/// latest release. Only returns when nothing was installed; otherwise restarts.
async fn apply_staged(app: &AppHandle) -> Result<(), String> {
    let dir = staging_dir(app)?;
    let Some(version) = staged_version(&dir) else {
        return Ok(());
    };
    log::info!("updater: verifying staged {version} before launch");

    // If offline, return Err and leave the staged package intact for next launch.
    let update = channel(app)?
        .timeout(LAUNCH_CHECK_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;

    let bytes = std::fs::read(dir.join("package"));
    let _ = std::fs::remove_dir_all(&dir);

    let Some(update) = update.filter(|u| u.version == version) else {
        log::info!("updater: staged {version} is stale; discarding");
        return Ok(());
    };
    let bytes = bytes.map_err(|e| e.to_string())?;
    verify(app, &bytes, &update.signature).inspect_err(|e| {
        log::error!("updater: signature verification failed for {version}: {e}");
    })?;

    log::info!("updater: installing staged {version} and restarting");
    update.install(bytes).map_err(|e| e.to_string())?;
    app.restart()
}

/// Snapshot builds follow `SNAPSHOT_MANIFEST`; release builds follow
/// `tauri.conf.json`'s `releases/latest` endpoint.
fn channel(app: &AppHandle) -> Result<UpdaterBuilder, String> {
    let builder = app
        .updater_builder()
        .version_comparator(|current, remote| is_newer(&remote.version, &current));
    if app.package_info().version.pre.is_empty() {
        return Ok(builder);
    }
    let url = SNAPSHOT_MANIFEST.parse().map_err(|e| format!("{e}"))?;
    builder.endpoints(vec![url]).map_err(|e| e.to_string())
}

fn is_newer<V: PartialOrd + ToString>(remote: &V, current: &V) -> bool {
    match snapshot_order(&remote.to_string(), &current.to_string()) {
        Some(order) => order == Ordering::Greater,
        None => remote > current,
    }
}

/// Orders two snapshots of the same train by `(year, week, letter_count, letters)`
/// so `26w50aa` sorts after `26w50z` rather than before `26w50b`.
fn snapshot_order(a: &str, b: &str) -> Option<Ordering> {
    let (train_a, key_a) = snapshot_key(a)?;
    let (train_b, key_b) = snapshot_key(b)?;
    (train_a == train_b).then(|| key_a.cmp(&key_b))
}

type LabelKey<'a> = (u32, u32, usize, &'a str);

fn snapshot_key(version: &str) -> Option<(&str, LabelKey<'_>)> {
    let version = version.split('+').next()?;
    let (train, label) = version.split_once('-')?;
    let (year, rest) = label.split_once('w')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (week, letters) = rest.split_at(digits);
    if year.len() != 2 || week.is_empty() || letters.is_empty() {
        return None;
    }
    if !letters.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let year = year.parse().ok()?;
    let week = week.parse().ok()?;
    Some((train, (year, week, letters.len(), letters)))
}

/// Starts the OTA lifecycle: applies any staged package, then calls `reveal` to
/// show (or keep hidden) the main window, then checks periodically in the
/// background. `reveal` runs only once a staged update has been dealt with, so
/// an install never happens under a window someone is looking at.
pub fn start(app: &AppHandle, enabled: bool, reveal: impl FnOnce(&AppHandle) + Send + 'static) {
    if !enabled || cfg!(debug_assertions) {
        reveal(app);
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = apply_staged(&app).await {
            log::warn!("updater: deferred staged update to next launch: {e}");
        }
        reveal(&app);
        loop {
            if let Err(e) = check_and_stage(&app, |_, _| {}).await {
                log::debug!("updater: background check did not complete: {e}");
            }
            tokio::time::sleep(CHECK_EVERY).await;
        }
    });
}

/// Returns the staged update version waiting for restart, if any.
#[tauri::command]
pub fn update_pending(app: AppHandle) -> Option<String> {
    staging_dir(&app).ok().and_then(|dir| staged_version(&dir))
}

/// Manual check-now button from Settings.
#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    on_progress: Channel<Progress>,
) -> Result<CheckResult, String> {
    check_and_stage(&app, |downloaded, total| {
        let _ = on_progress.send(Progress { downloaded, total });
    })
    .await
}

/// Restarts the app so `apply_staged` installs the downloaded update immediately.
#[tauri::command]
pub fn update_restart(app: AppHandle) {
    log::info!("updater: restarting to install staged update");
    mark_restart_hidden(&app);
    crate::shutdown_shell(&app);
    app.restart();
}

fn hidden_marker(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_local_data_dir()
        .ok()
        .map(|dir| dir.join(HIDDEN_MARKER))
}

/// Call just before restarting: when the main window is hidden in the tray, a
/// marker makes the restarted app stay in the tray. It stays until
/// [`clear_restart_hidden`], so the second restart — installing a staged update
/// at launch — keeps the window hidden as well.
pub fn mark_restart_hidden(app: &AppHandle) {
    let hidden = app
        .get_webview_window("main")
        .is_some_and(|w| !w.is_visible().unwrap_or(true));
    if !hidden {
        return;
    }
    let Some(path) = hidden_marker(app) else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match std::fs::write(&path, "") {
        Ok(()) => log::info!("updater: main window is in the tray; the restart stays there"),
        Err(e) => log::warn!("updater: could not leave the hidden-restart marker: {e}"),
    }
}

/// Whether this launch is a restart taken with the main window in the tray.
pub fn restart_hidden(app: &AppHandle) -> bool {
    hidden_marker(app).is_some_and(|path| marker_fresh(&path, HIDDEN_MARKER_TTL))
}

pub fn clear_restart_hidden(app: &AppHandle) {
    if let Some(path) = hidden_marker(app) {
        let _ = std::fs::remove_file(path);
    }
}

/// `path` exists and was written less than `ttl` ago.
fn marker_fresh(path: &Path, ttl: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < ttl)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::{Greater, Less};

    #[test]
    fn a_hidden_restart_marker_counts_only_while_fresh() {
        let dir = std::env::temp_dir().join(format!("qn-updater-marker-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(HIDDEN_MARKER);
        let _ = std::fs::remove_file(&path);
        assert!(!marker_fresh(&path, HIDDEN_MARKER_TTL), "no marker");
        std::fs::write(&path, "").unwrap();
        assert!(marker_fresh(&path, HIDDEN_MARKER_TTL));
        assert!(
            !marker_fresh(&path, Duration::ZERO),
            "a stale marker is ignored"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn later(a: &str, b: &str) -> bool {
        snapshot_order(a, b) == Some(Greater) && snapshot_order(b, a) == Some(Less)
    }

    #[test]
    fn snapshots_of_a_train_follow_their_labels() {
        assert!(later("26.1.0-26w50b", "26.1.0-26w50a"));
        assert!(later("26.1.0-26w51a", "26.1.0-26w50p"));
    }

    #[test]
    fn twenty_seventh_snapshot_follows_twenty_sixth() {
        assert!(later("26.1.0-26w50aa", "26.1.0-26w50z"));
        assert!(later("26.1.0-26w50ab", "26.1.0-26w50aa"));
    }

    #[test]
    fn non_matching_versions_delegate_to_semver() {
        assert_eq!(snapshot_order("26.2.0-26w51a", "26.1.0-26w50z"), None);
        assert_eq!(snapshot_order("26.1.0", "26.1.0-26w50a"), None);
        assert_eq!(snapshot_order("26.1.0-rc.1", "26.1.0-26w50a"), None);
    }

    #[test]
    fn pubkey_in_tauri_conf_decodes() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let pubkey = conf["plugins"]["updater"]["pubkey"].as_str().unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(pubkey.trim())
            .unwrap();
        let text = String::from_utf8(decoded).unwrap();
        assert!(minisign_verify::PublicKey::decode(&text).is_ok());
    }
}
