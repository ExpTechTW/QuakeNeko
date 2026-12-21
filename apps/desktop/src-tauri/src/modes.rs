//! How the process runs: the windowed app, a manual window, or a headless check.

use std::io::{self, Write};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Smoke mode gives the page this long to draw a frame.
pub(crate) const SMOKE_TIMEOUT: Duration = Duration::from_secs(30);

/// The checked-in version-1 frame. Smoke mode sends these bytes and nothing synthetic.
pub(crate) const SMOKE_FRAME: &[u8] =
    include_bytes!("../../../../crates/qn-engine/tests/fixtures/frame_v1.bin");

/// Set once smoke mode has printed a result, so the timeout cannot exit over it.
pub(crate) static SMOKE_DONE: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Normal,
    Smoke,
    Realcheck(u64),
    /// Save fixture frames that are not already on disk, then exit.
    Record,
    /// Run the 2026-11-08 event through the real shell, then exit.
    Eventcheck,
    /// Unified manual analysis window (historical FDSN queries + local file imports,
    /// independent of the live automatic-monitoring stream).
    Manual,
}

pub(crate) fn mode_from_env() -> Mode {
    let smoke = std::env::var("QN_SMOKE").ok();
    let record = std::env::var("QN_RECORD").ok();
    let eventcheck = std::env::var("QN_EVENTCHECK").ok();
    let realcheck = std::env::var("QN_REALCHECK").ok();
    mode_from_values(
        smoke.as_deref(),
        record.as_deref(),
        eventcheck.as_deref(),
        realcheck.as_deref(),
    )
}

/// `QN_SMOKE`, `QN_RECORD` and `QN_EVENTCHECK` are on when the value is `1`.
/// `QN_REALCHECK` is a positive number of seconds. The first match wins.
pub(crate) fn mode_from_values(
    smoke: Option<&str>,
    record: Option<&str>,
    eventcheck: Option<&str>,
    realcheck: Option<&str>,
) -> Mode {
    if smoke == Some("1") {
        return Mode::Smoke;
    }
    if record == Some("1") {
        return Mode::Record;
    }
    if eventcheck == Some("1") {
        return Mode::Eventcheck;
    }
    if let Some(raw) = realcheck
        && let Ok(seconds) = raw.parse::<u64>()
        && seconds > 0
    {
        return Mode::Realcheck(seconds);
    }
    Mode::Normal
}

pub(crate) fn smoke_ok(version: &str) -> bool {
    let mut out = io::stdout().lock();
    writeln!(out, "smoke-test ok: {version}").is_ok() && out.flush().is_ok()
}

pub(crate) fn smoke_timeout() {
    let mut err = io::stderr().lock();
    if writeln!(err, "smoke-test timed out after 30s").is_ok() {
        let _flushed = err.flush();
    }
}

/// A test-only setting for browser runs over the bridge (`--features bridge`
/// with `QN_BRIDGE` set): `QN_CATALOG_URL` points the catalogue at another
/// FDSN event service, `QN_SYNGINE_URL` the W phase's Green's functions at
/// another Syngine (an FDSN base URL), `QN_NTP_SERVER` the clock at another
/// NTP host, `QN_DISCORD_API_BASE` the Discord notifications at a mock
/// (replacing `https://discord.com` of every webhook URL). The windowed app
/// never reads them.
pub(crate) fn bridge_override(name: &str) -> Option<String> {
    if !cfg!(feature = "bridge") || std::env::var_os("QN_BRIDGE").is_none() {
        return None;
    }
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eventcheck_mode_parses_beside_the_other_shell_modes() {
        assert_eq!(mode_from_values(None, None, None, None), Mode::Normal);
        assert_eq!(mode_from_values(Some("1"), None, None, None), Mode::Smoke);
        assert_eq!(mode_from_values(None, Some("1"), None, None), Mode::Record);
        assert_eq!(
            mode_from_values(None, None, Some("1"), None),
            Mode::Eventcheck
        );
        assert_eq!(
            mode_from_values(None, None, None, Some("30")),
            Mode::Realcheck(30)
        );
        assert_eq!(
            mode_from_values(None, None, Some("0"), Some("0")),
            Mode::Normal
        );
        assert_eq!(
            mode_from_values(Some("1"), Some("1"), Some("1"), Some("10")),
            Mode::Smoke
        );
        assert_eq!(
            mode_from_values(None, Some("1"), Some("1"), Some("10")),
            Mode::Record
        );
        assert_eq!(
            mode_from_values(None, None, Some("1"), Some("10")),
            Mode::Eventcheck
        );
    }
}
