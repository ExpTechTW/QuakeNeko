//! Event folders, report and PNG saving, and waveform file import.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc;

use super::blocking;
use crate::hub::ShellHub;

#[tauri::command]
pub(crate) fn open_auto_events_dir(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.open_auto_events_dir()
}

#[tauri::command]
pub(crate) fn open_saved_events_dir(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
) -> Result<(), String> {
    hub.shell_for(window.label())?.open_saved_events_dir()
}

/// `png`, or other bytes, as a page gets it: base64 text.
pub(crate) fn png_base64(png: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(png)
}

#[tauri::command]
pub(crate) async fn render_report_png(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
) -> Result<String, String> {
    let shell = hub.shell_for(window.label())?;
    let png = blocking(move || shell.render_report_png(&theme, tz_offset_secs))
        .await
        .map_err(|err| format!("report task failed: {err}"))??;
    Ok(png_base64(&png))
}

#[tauri::command]
pub(crate) async fn save_report_png(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let shell = hub.shell_for(window.label())?;
    let png = blocking(move || shell.render_report_png(&theme, tz_offset_secs))
        .await
        .map_err(|err| format!("report task failed: {err}"))??;
    save_png_dialog(
        &app,
        &png,
        "Save Location Report Image",
        default_name,
        "quakeneko-report.png",
    )
}

/// The intensity map's share image of `[t0, t1]` on `scale` (the
/// frontend's `IntensityScaleId`), base64 PNG.
#[tauri::command]
pub(crate) async fn render_intensity_png(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
    scale: String,
    t0: f64,
    t1: f64,
) -> Result<String, String> {
    let shell = hub.shell_for(window.label())?;
    let png = blocking(move || shell.render_intensity_png(&theme, tz_offset_secs, scale, t0, t1))
        .await
        .map_err(|err| format!("intensity image task failed: {err}"))??;
    Ok(png_base64(&png))
}

/// The intensity map's share image, saved where the user picks: the path
/// written, or `None` when the dialog was cancelled.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub(crate) async fn save_intensity_png(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    theme: String,
    tz_offset_secs: i32,
    scale: String,
    t0: f64,
    t1: f64,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    let shell = hub.shell_for(window.label())?;
    let png = blocking(move || shell.render_intensity_png(&theme, tz_offset_secs, scale, t0, t1))
        .await
        .map_err(|err| format!("intensity image task failed: {err}"))??;
    save_png_dialog(
        &app,
        &png,
        "Save Intensity Map Image",
        default_name,
        "quakeneko-intensity.png",
    )
}

#[tauri::command]
pub(crate) async fn save_png_bytes(
    app: tauri::AppHandle,
    png_base64: String,
    default_name: Option<String>,
) -> Result<Option<String>, String> {
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD
        .decode(png_base64.trim())
        .map_err(|err| format!("invalid png base64: {err}"))?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("payload is not a valid PNG image".into());
    }
    save_png_dialog(
        &app,
        &png,
        "Save Analysis Image",
        default_name,
        "quakeneko-analysis.png",
    )
}

/// The name a save dialog offers: `default_name`, unless it is blank.
fn png_file_name(default_name: Option<String>, fallback: &str) -> String {
    default_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| fallback.into())
}

/// Asks where to save `png`, on the main thread, and writes it there.
/// `Ok(None)` when the dialog was cancelled; else the path written.
pub(crate) fn save_png_dialog(
    app: &tauri::AppHandle,
    png: &[u8],
    title: &'static str,
    default_name: Option<String>,
    fallback_name: &str,
) -> Result<Option<String>, String> {
    let file_name = png_file_name(default_name, fallback_name);
    let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
    app.run_on_main_thread(move || {
        let picked = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("PNG Image", &["png"])
            .set_file_name(&file_name)
            .save_file();
        let _ = tx.send(picked);
    })
    .map_err(|err| err.to_string())?;
    let Some(path) = rx.recv().map_err(|err| err.to_string())? else {
        return Ok(None);
    };
    std::fs::write(&path, png).map_err(|err| format!("{}: {err}", path.display()))?;
    Ok(Some(path.display().to_string()))
}

#[tauri::command]
pub(crate) async fn pick_mseed_files(
    app: tauri::AppHandle,
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    append: Option<bool>,
) -> Result<usize, String> {
    let (tx, rx) = mpsc::channel::<Option<Vec<PathBuf>>>();
    app.run_on_main_thread(move || {
        // On macOS, `rfd` calls deprecated `NSOpenPanel.setAllowedFileTypes:` with every
        // filter extension flattened together, which can disable/gray out `.csv` or custom
        // seismological files (`.mseed`, `.sac`, etc.) when mixed with unregistered extensions.
        // Leave macOS unfiltered (same as `pick_and_import_response_files`), while keeping
        // convenient format filters on Windows and Linux.
        #[cfg(target_os = "macos")]
        let picked = rfd::FileDialog::new()
            .set_title("Open Seismic Waveform")
            .pick_files();
        #[cfg(not(target_os = "macos"))]
        let picked = rfd::FileDialog::new()
            .set_title("Open Seismic Waveform")
            .add_filter(
                "Seismic Waveforms",
                &[
                    "mseed", "miniseed", "seed", "ms", "mseed2", "mseed3", "sac", "saca", "sgy",
                    "segy", "su", "txt", "csv", "tsv", "asc", "ascii", "dat",
                ],
            )
            .add_filter("MiniSEED", &["mseed", "miniseed", "seed", "ms"])
            .add_filter("SAC", &["sac", "saca"])
            .add_filter("SEG-Y / SU", &["sgy", "segy", "su"])
            .add_filter(
                "ASCII / TXT / CSV",
                &["txt", "csv", "tsv", "asc", "ascii", "dat"],
            )
            .add_filter("All Files", &["*"])
            .pick_files();
        let _ = tx.send(picked);
    })
    .map_err(|err| err.to_string())?;
    let picked = blocking(move || rx.recv().ok().flatten()).await?;
    let Some(paths) = picked else {
        return Ok(0);
    };
    if paths.is_empty() {
        return Ok(0);
    }
    hub.shell_for(window.label())?
        .load_mseed(paths, append.unwrap_or(false))
}

#[tauri::command]
pub(crate) fn import_mseed_paths(
    window: tauri::Window,
    hub: tauri::State<'_, Arc<ShellHub>>,
    paths: Vec<String>,
    append: Option<bool>,
) -> Result<usize, String> {
    hub.shell_for(window.label())?
        .import_mseed_paths(paths, append.unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_default_name_falls_back() {
        let name = |given: Option<&str>| png_file_name(given.map(str::to_owned), "fallback.png");
        assert_eq!(name(None), "fallback.png");
        assert_eq!(name(Some("")), "fallback.png");
        assert_eq!(name(Some("  \t")), "fallback.png");
        assert_eq!(name(Some(" event.png ")), " event.png ");
    }
}
