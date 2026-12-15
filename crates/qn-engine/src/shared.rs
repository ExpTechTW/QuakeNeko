//! The app-wide singletons every engine of one process shares
//! (docs/STATE.md 3.2): the settings store, its typed [`ConfigStore`], and
//! the one NTP clock.
//!
//! The desktop shell builds exactly one [`SharedState`] at startup and hands
//! its `Arc` to every engine through [`crate::EngineConfig::shared`]. It is
//! injected rather than a `static` so the test binaries, which spawn many
//! engines in one process, never leak settings between tests.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use qn_net::{
    ClockStatus, DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, FALLBACK_NTP, NetClock, NetClockHandle,
};
use qn_store::{Store, StoreError};

use crate::config::ConfigStore;
use crate::service::EngineClock;

/// The settings database's file name, in the app data directory.
pub const STORE_FILENAME: &str = "quakeneko.db";

/// Which clock [`SharedState::new`] starts.
pub enum ClockSpec {
    /// The system clock, with no network: smoke mode and tests.
    System,
    /// One NTP clock. It syncs with `host` when set (a test override), else
    /// with the stored `time.ntp_server`, else with [`EXPTECH_NTP`]; each
    /// server in `fallbacks` is tried when that one fails.
    Ntp {
        host: Option<String>,
        fallbacks: Vec<String>,
    },
    /// A clock that is already running (tests).
    Running(NetClockHandle),
}

impl ClockSpec {
    /// The product clock: `host`, `time.ntp_server` or the built-in server,
    /// with [`FALLBACK_NTP`] behind it.
    pub fn ntp(host: Option<String>) -> ClockSpec {
        ClockSpec::Ntp {
            host,
            fallbacks: vec![FALLBACK_NTP.to_owned()],
        }
    }
}

/// The store, the settings over it, and the one clock (docs/STATE.md 3.2).
pub struct SharedState {
    /// `quakeneko.db`, or an in-memory store in the check modes and tests.
    pub store: Store,
    /// Typed, validated sections over [`Self::store`]; the only settings writer.
    pub config: ConfigStore,
    clock: Arc<NetClock>,
    /// The sync thread of [`Self::clock`]; `None` for the system clock.
    handle: Mutex<Option<NetClockHandle>>,
}

impl SharedState {
    /// Start the clock `spec` describes over `store`.
    pub fn new(store: Store, spec: ClockSpec) -> Arc<SharedState> {
        let config = ConfigStore::new(store.clone());
        let handle = match spec {
            ClockSpec::System => None,
            ClockSpec::Running(handle) => Some(handle),
            ClockSpec::Ntp { host, fallbacks } => {
                let host = host.unwrap_or_else(|| configured_ntp_host(&config));
                Some(NetClock::spawn_with_fallbacks(
                    host,
                    fallbacks,
                    DEFAULT_SYNC_INTERVAL,
                ))
            }
        };
        let clock = handle
            .as_ref()
            .map_or_else(NetClock::system, |h| Arc::clone(&h.clock));
        Arc::new(SharedState {
            store,
            config,
            clock,
            handle: Mutex::new(handle),
        })
    }

    /// A private in-memory store: the check modes, the bridge and tests.
    pub fn in_memory(spec: ClockSpec) -> Result<Arc<SharedState>, StoreError> {
        Ok(SharedState::new(Store::in_memory()?, spec))
    }

    /// Open `<dir>/quakeneko.db`, creating `dir` first.
    pub fn open_store(dir: &Path) -> Result<Store, StoreError> {
        std::fs::create_dir_all(dir).map_err(|source| StoreError::Io {
            context: format!("create {}", dir.display()),
            source,
        })?;
        Store::open(store_path(dir))
    }

    /// The one clock, for [`crate::Engine::spawn`].
    pub fn clock(&self) -> Arc<dyn EngineClock> {
        self.clock.clone()
    }

    /// What the clock last did. The system clock reports `synced: false`,
    /// offset 0 and an empty server.
    pub fn clock_status(&self) -> ClockStatus {
        self.clock.status()
    }

    /// Point the running clock at `host` and sync at once. The system clock
    /// has no server to change: returns false.
    pub fn set_ntp_server(&self, host: &str) -> bool {
        match lock(&self.handle).as_ref() {
            Some(handle) => {
                handle.set_server(host);
                true
            }
            None => false,
        }
    }

    /// Stop the clock's sync thread. The clock keeps its last offset.
    pub fn stop_clock(&self) {
        if let Some(handle) = lock(&self.handle).take() {
            handle.stop();
        }
    }
}

/// `<dir>/quakeneko.db`.
pub fn store_path(dir: &Path) -> PathBuf {
    dir.join(STORE_FILENAME)
}

/// The NTP host the settings ask for: `time.ntp_server`, or [`EXPTECH_NTP`]
/// when it is unset or the store cannot be read.
pub fn configured_ntp_host(config: &ConfigStore) -> String {
    match config.view() {
        Ok(view) => view
            .time
            .ntp_server
            .unwrap_or_else(|| EXPTECH_NTP.to_owned()),
        Err(err) => {
            log::warn!("settings: cannot read the NTP server ({err}); using {EXPTECH_NTP}");
            EXPTECH_NTP.to_owned()
        }
    }
}

impl fmt::Debug for SharedState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedState")
            .field("store", &self.store)
            .field("ntp_server", &self.clock.status().server)
            .finish_non_exhaustive()
    }
}

/// Identity: two engines share state only when they hold the same one.
impl PartialEq for SharedState {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use std::net::UdpSocket;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::config::ConfigCommand;

    fn set_time(config: &ConfigStore, host: &str) {
        let Some(patch) = json!({ "ntp_server": host }).as_object().cloned() else {
            panic!("patch object");
        };
        config
            .apply(ConfigCommand::Set {
                section: "time".into(),
                patch,
            })
            .expect("set time");
    }

    /// A local UDP port nobody answers: the clock tries it and fails, offline.
    fn silent_ntp() -> (UdpSocket, String) {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("bind");
        let addr = sock.local_addr().expect("address").to_string();
        (sock, addr)
    }

    #[test]
    fn configured_ntp_host_is_the_stored_server_or_the_built_in_one() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("store");
        assert_eq!(configured_ntp_host(&shared.config), EXPTECH_NTP);
        set_time(&shared.config, "ntp.example:1123");
        assert_eq!(configured_ntp_host(&shared.config), "ntp.example:1123");
    }

    #[test]
    fn the_system_clock_has_no_server_to_change() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("store");
        let status = shared.clock_status();
        assert!(!status.synced);
        assert_eq!(status.offset_s, 0.0);
        assert_eq!(status.server, "");
        assert!(!shared.set_ntp_server("ntp.example"));
        assert_eq!(shared.clock_status().server, "");
        shared.stop_clock();
    }

    #[test]
    fn the_ntp_clock_starts_with_time_ntp_server_unless_overridden() {
        let (_quiet, stored) = silent_ntp();
        let (_other, forced) = silent_ntp();
        let store = Store::in_memory().expect("store");
        set_time(&ConfigStore::new(store.clone()), &stored);
        let shared = SharedState::new(
            store.clone(),
            ClockSpec::Ntp {
                host: None,
                fallbacks: Vec::new(),
            },
        );
        assert_eq!(shared.clock_status().server, stored);
        shared.stop_clock();

        let shared = SharedState::new(
            store,
            ClockSpec::Ntp {
                host: Some(forced.clone()),
                fallbacks: Vec::new(),
            },
        );
        assert_eq!(shared.clock_status().server, forced);
        shared.stop_clock();
    }

    #[test]
    fn a_running_clock_is_kept_and_retargeted() {
        let (_first, first) = silent_ntp();
        let (_second, second) = silent_ntp();
        let handle = NetClock::spawn(first.clone(), Duration::from_secs(3_600));
        let shared = SharedState::in_memory(ClockSpec::Running(handle)).expect("store");
        assert_eq!(shared.clock_status().server, first);
        assert!(shared.set_ntp_server(&second));
        assert_eq!(shared.clock_status().server, second);
        shared.stop_clock();
        assert!(!shared.set_ntp_server(&first), "a stopped clock is let go");
    }

    #[test]
    fn open_store_creates_the_directory_and_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "qn-shared-{}-{}",
            std::process::id(),
            qn_core::time::now().to_bits()
        ));
        let nested = dir.join("app data");
        let store = SharedState::open_store(&nested).expect("open");
        assert_eq!(store.path(), Some(store_path(&nested).as_path()));
        assert!(store_path(&nested).is_file());
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_states_are_equal_only_to_themselves() {
        let a = SharedState::in_memory(ClockSpec::System).expect("store");
        let b = SharedState::in_memory(ClockSpec::System).expect("store");
        assert_eq!(*a, *a);
        assert_ne!(*a, *b);
        let debug = format!("{a:?}");
        assert!(debug.starts_with("SharedState"), "{debug}");
    }
}
