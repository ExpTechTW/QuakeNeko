//! Keeps QuakeNeko at full speed while hidden in the background tray on
//! Windows (EcoQoS + WebView2 switches); macOS App Nap is managed dynamically
//! by [`crate::nap::AppNap`] alongside `backgroundThrottling: "disabled"` in
//! `tauri.conf.json`.

#[cfg(windows)]
const WEBVIEW2_SWITCHES: &str = "--disable-background-timer-throttling \
     --disable-renderer-backgrounding --disable-backgrounding-occluded-windows";
#[cfg(windows)]
const WEBVIEW2_ARGS_VAR: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";

static STATE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Logs what [`keep_awake`] configured once the logger is initialised.
pub fn log_state() {
    if let Some(state) = STATE.get() {
        log::info!("awake: {state}");
    }
}

/// Must be called early in `run()` before any WebView or worker threads start.
pub fn keep_awake() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling, SetProcessInformation,
        };
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        // SAFETY: `state` is a valid initialised PROCESS_POWER_THROTTLING_STATE
        // living across the synchronous Win32 call.
        let qos = unsafe {
            SetProcessInformation(
                GetCurrentProcess(),
                ProcessPowerThrottling,
                std::ptr::from_ref(&state).cast(),
                std::mem::size_of_val(&state) as u32,
            )
        };
        let qos_msg = match qos {
            Ok(()) => "EcoQoS disabled".to_string(),
            Err(e) => format!("EcoQoS opt-out failed ({e})"),
        };
        let args = match std::env::var(WEBVIEW2_ARGS_VAR) {
            Ok(set) if set.contains(WEBVIEW2_SWITCHES) => None,
            Ok(set) if !set.trim().is_empty() => Some(format!("{set} {WEBVIEW2_SWITCHES}")),
            _ => Some(WEBVIEW2_SWITCHES.to_string()),
        };
        if let Some(args) = &args {
            // SAFETY: called at process startup before spawning threads.
            unsafe {
                std::env::set_var(WEBVIEW2_ARGS_VAR, args);
            }
        }
        let _ = STATE.set(format!(
            "{qos_msg}; {WEBVIEW2_ARGS_VAR}={}",
            std::env::var(WEBVIEW2_ARGS_VAR).unwrap_or_default()
        ));
    }
}
