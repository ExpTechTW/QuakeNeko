//! Tauri commands, by area. `run` registers every one in `generate_handler!`.

pub(crate) mod backup;
pub(crate) mod config;
pub(crate) mod engine;
pub(crate) mod files;
pub(crate) mod history;
pub(crate) mod logs;
pub(crate) mod monitor;
pub(crate) mod responses;
pub(crate) mod tsunami;
pub(crate) mod windows;

/// Runs `work` on the Tauri async runtime's blocking pool, off the command's
/// task, and waits for it. `Err` only when `work` panicked or was cancelled.
pub(crate) async fn blocking<T, F>(work: F) -> Result<T, String>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocking_returns_what_the_work_returns() {
        let got = tauri::async_runtime::block_on(blocking(|| 6 * 7));
        assert_eq!(got, Ok(42));
        let refused: Result<Result<u8, String>, String> =
            tauri::async_runtime::block_on(blocking(|| Err("no".to_string())));
        assert_eq!(refused, Ok(Err("no".into())));
    }

    #[test]
    fn a_panic_in_the_work_is_an_error() {
        let got = tauri::async_runtime::block_on(blocking(|| -> u8 { panic!("boom") }));
        assert!(got.is_err());
    }
}
