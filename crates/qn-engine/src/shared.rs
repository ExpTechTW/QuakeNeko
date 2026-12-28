//! The app-wide singletons every engine of one process shares
//! (docs/STATE.md, "Shared state"): the settings store, its typed [`ConfigStore`], the
//! response epochs in it, the station registry, the 3-D travel-time table
//! services, and the one NTP clock.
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
use qn_pipeline::PipelineError;
use qn_pipeline::models::TableService;
use qn_store::{Store, StoreError};
use qn_velocity::BuildParams;

use crate::config::ConfigStore;
use crate::memory::TableMemory;
use crate::responses::{
    ResponseInventorySummary, ResponseStore, combined_summary_with_revision, install_responses,
    install_temporary_responses,
};
use crate::service::{CatalogItem, EngineClock};
use crate::stations::StationRegistry;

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

/// The store, the settings over it, the station registry, and the one clock
/// (docs/STATE.md, "Shared state").
pub struct SharedState {
    /// `quakeneko.db`, or an in-memory store in the check modes and tests.
    pub store: Store,
    /// Typed, validated sections over [`Self::store`]; the only settings writer.
    pub config: ConfigStore,
    /// The instrument response epochs in [`Self::store`]. The desktop
    /// shell installs it for the engine's free lookup functions
    /// ([`Self::install_responses`]).
    pub responses: ResponseStore,
    /// The temporary response epochs: the ones the user chose to use only
    /// until QuakeNeko quits, over a private in-memory store that never
    /// touches [`Self::store`]. Every engine and window of the process
    /// shares it; lookups prefer it at the same channel match.
    pub temporary_responses: ResponseStore,
    /// The station metadata every engine reads and writes (docs/STATE.md, "Station metadata").
    pub stations: StationRegistry,
    /// The 3-D travel-time table services every engine builds through
    /// (docs/STATE.md, "Travel-time tables"): a station's tables are queued and built once
    /// per process.
    pub tables: TableRegistry,
    /// The live engine's latest earthquake catalogue items. The live engine
    /// owns the catalogue; a manual engine loads a catalogue event from here
    /// (docs/STATE.md, "The earthquake catalogue").
    catalog: Mutex<Vec<CatalogItem>>,
    clock: Arc<NetClock>,
    /// The sync thread of [`Self::clock`]; `None` for the system clock.
    handle: Mutex<Option<NetClockHandle>>,
    /// `time.ntp_server` as the clock last followed it: at spawn, then
    /// after each change [`Self::follow_time_settings`] applied.
    followed_ntp: Mutex<Option<String>>,
}

impl SharedState {
    /// Start the clock `spec` describes over `store`. Fails only when the
    /// in-memory store of the temporary responses cannot be opened.
    pub fn new(store: Store, spec: ClockSpec) -> Result<Arc<SharedState>, StoreError> {
        let config = ConfigStore::new(store.clone());
        let responses = ResponseStore::new(store.clone());
        let temporary_responses = ResponseStore::open_temporary()?;
        // Unset, the built-in server, when the store cannot be read.
        let followed_ntp = config.time().ok().and_then(|time| time.ntp_server);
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
        Ok(Arc::new(SharedState {
            store,
            config,
            responses,
            temporary_responses,
            stations: StationRegistry::new(),
            tables: TableRegistry::new(),
            catalog: Mutex::new(Vec::new()),
            clock,
            handle: Mutex::new(handle),
            followed_ntp: Mutex::new(followed_ntp),
        }))
    }

    /// A private in-memory store: the check modes, the bridge and tests.
    pub fn in_memory(spec: ClockSpec) -> Result<Arc<SharedState>, StoreError> {
        SharedState::new(Store::in_memory()?, spec)
    }

    /// Installs [`Self::responses`] and [`Self::temporary_responses`] for
    /// the engine's free lookup functions ([`crate::install_responses`],
    /// [`crate::install_temporary_responses`]), before any engine starts.
    pub fn install_responses(&self) {
        install_responses(self.responses.clone());
        install_temporary_responses(self.temporary_responses.clone());
    }

    /// The saved responses' summary with the temporary counts, and the
    /// revision the `responses` notice carries
    /// ([`combined_summary_with_revision`]): it grows with every write to
    /// either store.
    pub fn responses_summary_with_revision(&self) -> (ResponseInventorySummary, u64) {
        combined_summary_with_revision(&self.responses, Some(&self.temporary_responses))
    }

    /// [`Self::responses_summary_with_revision`] without the revision.
    pub fn responses_summary(&self) -> ResponseInventorySummary {
        self.responses_summary_with_revision().0
    }

    /// Open `<dir>/quakeneko.db`, creating `dir` first.
    pub fn open_store(dir: &Path) -> Result<Store, StoreError> {
        std::fs::create_dir_all(dir).map_err(|source| StoreError::Io {
            context: format!("create {}", dir.display()),
            source,
        })?;
        Store::open(store_path(dir))
    }

    /// The catalogue item `id` the live engine last fetched.
    pub fn catalog_item(&self, id: &str) -> Option<CatalogItem> {
        lock(&self.catalog)
            .iter()
            .find(|item| item.id == id)
            .cloned()
    }

    /// The live engine's latest catalogue items, replacing the previous ones.
    pub fn set_catalog_items(&self, items: Vec<CatalogItem>) {
        *lock(&self.catalog) = items;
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

    /// Point the clock at the stored `time.ntp_server` (the built-in server
    /// when it is `null`) when it differs from the value the clock last
    /// followed: `set{time}` from any window, or a restored backup
    /// (docs/STATE.md, "The clock"). A change of something else, or the same
    /// value written again, leaves the clock alone, so a clock started on a
    /// test override keeps it until the setting really changes. Returns true
    /// when the clock was pointed at a new server.
    pub fn follow_time_settings(&self) -> bool {
        let configured = match self.config.time() {
            Ok(time) => time.ntp_server,
            Err(err) => {
                log::warn!("settings: cannot read the NTP server ({err})");
                return false;
            }
        };
        {
            let mut followed = lock(&self.followed_ntp);
            if *followed == configured {
                return false;
            }
            followed.clone_from(&configured);
        }
        let host = configured.unwrap_or_else(|| EXPTECH_NTP.to_owned());
        self.set_ntp_server(&host)
    }

    /// Stop the clock's sync thread. The clock keeps its last offset.
    pub fn stop_clock(&self) {
        if let Some(handle) = lock(&self.handle).take() {
            handle.stop();
        }
    }
}

/// Stations a table service builds at a time: each holds ~0.3–0.5 GB
/// while it builds, so one per process.
const TABLE_BATCH: usize = 1;

/// The 3-D travel-time table services of one process (docs/STATE.md,
/// "Travel-time tables"): one [`TableService`] for each velocity directory, cache directory
/// and set of build parameters, opened by the first engine that needs it.
/// Every engine asking for the same one shares its builds and its tables,
/// so the live engine and the manual ones never build a station twice nor
/// write the same cache file at once. A clone shares the same services.
#[derive(Clone, Default)]
pub struct TableRegistry {
    open: Arc<Mutex<Vec<OpenTables>>>,
}

struct OpenTables {
    velocity_dir: PathBuf,
    cache_dir: PathBuf,
    params: BuildParams,
    service: TableService,
}

impl TableRegistry {
    /// No service open yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The service keeping tables built through `velocity_dir`'s 3-D model
    /// with `params` in `cache_dir`: the one already open, else a new one.
    /// Errors when the 3-D model cannot be read or `params` are unusable.
    pub fn open(
        &self,
        velocity_dir: &Path,
        cache_dir: &Path,
        params: BuildParams,
    ) -> Result<TableService, PipelineError> {
        let mut open = lock(&self.open);
        if let Some(found) = open.iter().find(|o| {
            o.velocity_dir == velocity_dir && o.cache_dir == cache_dir && o.params == params
        }) {
            return Ok(found.service.clone());
        }
        let service = TableService::new(velocity_dir, cache_dir, params, TABLE_BATCH)?;
        open.push(OpenTables {
            velocity_dir: velocity_dir.to_owned(),
            cache_dir: cache_dir.to_owned(),
            params,
            service: service.clone(),
        });
        Ok(service)
    }

    /// How many services are open.
    pub fn service_count(&self) -> usize {
        lock(&self.open).len()
    }

    /// The tables of every open service, and where they are.
    pub fn memory(&self) -> TableMemory {
        let mut sum = TableMemory::default();
        for open in lock(&self.open).iter() {
            let tables = open.service.snapshot();
            let (held, mapped) = tables.bytes();
            sum.stations += tables.len();
            sum.held += held;
            sum.mapped += mapped;
        }
        sum
    }

    /// Station builds started by every open service, failed ones included;
    /// tables loaded from a cache directory are not counted.
    pub fn builds(&self) -> usize {
        lock(&self.open).iter().map(|o| o.service.builds()).sum()
    }
}

impl fmt::Debug for TableRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let open = lock(&self.open);
        f.debug_list()
            .entries(open.iter().map(|o| &o.service))
            .finish()
    }
}

/// `<dir>/quakeneko.db`.
pub fn store_path(dir: &Path) -> PathBuf {
    dir.join(STORE_FILENAME)
}

/// The NTP host the settings ask for: `time.ntp_server`, or [`EXPTECH_NTP`]
/// when it is unset or the store cannot be read.
pub fn configured_ntp_host(config: &ConfigStore) -> String {
    match config.time() {
        Ok(time) => time.ntp_server.unwrap_or_else(|| EXPTECH_NTP.to_owned()),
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
                base_revision: None,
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
        )
        .expect("shared state");
        assert_eq!(shared.clock_status().server, stored);
        shared.stop_clock();

        let shared = SharedState::new(
            store,
            ClockSpec::Ntp {
                host: Some(forced.clone()),
                fallbacks: Vec::new(),
            },
        )
        .expect("shared state");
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
    fn the_clock_follows_time_ntp_server_only_when_it_changes() {
        let (_first, first) = silent_ntp();
        let (_second, second) = silent_ntp();
        let (_forced, forced) = silent_ntp();
        let store = Store::in_memory().expect("store");
        set_time(&ConfigStore::new(store.clone()), &first);
        // Started on a test override: nothing changed yet, so the clock
        // keeps it.
        let shared = SharedState::new(
            store,
            ClockSpec::Ntp {
                host: Some(forced.clone()),
                fallbacks: Vec::new(),
            },
        )
        .expect("shared state");
        assert!(!shared.follow_time_settings());
        assert_eq!(shared.clock_status().server, forced);

        // Another section, or the same server written again: no change.
        let Some(patch) = json!({ "show_labels": false }).as_object().cloned() else {
            panic!("patch object");
        };
        shared
            .config
            .apply(ConfigCommand::Set {
                section: "map".into(),
                patch,
                base_revision: None,
            })
            .expect("set map");
        set_time(&shared.config, &first);
        assert!(!shared.follow_time_settings());
        assert_eq!(shared.clock_status().server, forced);

        // A new server: the clock switches at once, and only once.
        set_time(&shared.config, &format!("  {second}  "));
        assert!(shared.follow_time_settings());
        assert_eq!(shared.clock_status().server, second);
        assert!(!shared.follow_time_settings());
        shared.stop_clock();

        // The system clock has no server to point anywhere.
        let system = SharedState::in_memory(ClockSpec::System).expect("store");
        set_time(&system.config, &first);
        assert!(!system.follow_time_settings());
        assert_eq!(system.clock_status().server, "");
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
    fn catalog_items_are_replaced_and_found_by_id() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("store");
        assert!(shared.catalog_item("us1").is_none());
        let item = |id: &str| CatalogItem {
            id: id.into(),
            time: 1.0,
            lat: 24.0,
            lon: 121.0,
            depth_km: Some(10.0),
            magnitude: Some(4.5),
            mag_type: None,
            place: String::new(),
        };
        shared.set_catalog_items(vec![item("us1"), item("us2")]);
        assert_eq!(shared.catalog_item("us2"), Some(item("us2")));
        shared.set_catalog_items(vec![item("us3")]);
        assert!(shared.catalog_item("us1").is_none());
        assert!(
            shared.stations.is_empty(),
            "a new registry per shared state"
        );
    }

    fn velocity() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime")
    }

    #[test]
    fn the_table_registry_opens_one_service_per_cache_and_parameters() {
        let shared = SharedState::in_memory(ClockSpec::System).expect("store");
        let tables = &shared.tables;
        assert_eq!(tables.service_count(), 0, "nothing is opened up front");
        let base = std::env::temp_dir().join(format!(
            "qn-shared-tables-{}-{}",
            std::process::id(),
            qn_core::time::now().to_bits()
        ));
        let (one, two) = (base.join("one"), base.join("two"));
        let params = BuildParams::default();
        let a = tables.open(&velocity(), &one, params).expect("open");
        assert_eq!(a.dir(), one.as_path());
        assert_eq!(a.params(), &params);
        let again = tables
            .clone()
            .open(&velocity(), &one, params)
            .expect("open");
        assert_eq!(a, again, "the same cache gets the same service");
        assert_eq!(tables.service_count(), 1);

        let elsewhere = tables.open(&velocity(), &two, params).expect("open");
        assert_ne!(a, elsewhere, "another cache directory");
        let finer = BuildParams {
            march_h: 1.0,
            ..params
        };
        let finer = tables.open(&velocity(), &one, finer).expect("open");
        assert_ne!(a, finer, "other build parameters");
        assert_eq!(tables.service_count(), 3);
        assert!(
            tables
                .open(Path::new("/nonexistent"), &one, params)
                .is_err()
        );
        assert_eq!(tables.service_count(), 3, "a failed open is not kept");
        assert_eq!(tables.builds(), 0);
        assert!(format!("{tables:?}").contains("TableService"));

        // Another shared state has services of its own.
        let other = SharedState::in_memory(ClockSpec::System).expect("store");
        assert_eq!(other.tables.service_count(), 0);
        assert_ne!(
            other.tables.open(&velocity(), &one, params).expect("open"),
            a
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn threads_opening_one_cache_at_once_share_one_service() {
        let tables = TableRegistry::new();
        let cache = std::env::temp_dir().join(format!(
            "qn-shared-tables-race-{}-{}",
            std::process::id(),
            qn_core::time::now().to_bits()
        ));
        let gate = Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (tables, cache, gate) = (tables.clone(), cache.clone(), Arc::clone(&gate));
                std::thread::spawn(move || {
                    gate.wait();
                    tables
                        .open(&velocity(), &cache, BuildParams::default())
                        .expect("open")
                })
            })
            .collect();
        let services: Vec<TableService> = handles
            .into_iter()
            .map(|h| h.join().expect("thread"))
            .collect();
        assert!(services.iter().all(|s| *s == services[0]));
        assert_eq!(tables.service_count(), 1);
        let _ = std::fs::remove_dir_all(&cache);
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

    /// The temporary responses live in their own in-memory store: an import
    /// there leaves the settings file's table empty; the summary counts
    /// them, with a revision that grows; installing puts both stores where
    /// the engine's free lookups find them.
    #[test]
    fn temporary_responses_stay_out_of_the_settings_file() {
        let _guard = crate::responses::INSTALL_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let dir = std::env::temp_dir().join(format!(
            "qn-shared-temp-responses-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let shared = SharedState::new(
            SharedState::open_store(&dir).expect("open the settings"),
            ClockSpec::System,
        )
        .expect("shared state");
        assert!(shared.temporary_responses.is_temporary());
        assert!(!shared.responses.is_temporary());
        assert!(shared.temporary_responses.store().path().is_none());
        assert_eq!(shared.store.path(), Some(store_path(&dir).as_path()));

        let file = dir.join("TW.xml");
        std::fs::write(
            &file,
            r#"<FDSNStationXML xmlns="http://www.fdsn.org/xml/station/1">
  <Network code="TW"><Station code="TMPS">
    <Channel code="HHZ" locationCode="" startDate="2018-01-01T00:00:00Z">
      <Response><InstrumentSensitivity><Value>7.0</Value><Frequency>1.0</Frequency>
        <InputUnits><Name>M/S</Name></InputUnits></InstrumentSensitivity></Response>
    </Channel>
  </Station></Network>
</FDSNStationXML>"#,
        )
        .expect("write");
        let (_, before) = shared.responses_summary_with_revision();
        shared
            .temporary_responses
            .import_paths(&[file])
            .expect("import");
        let (summary, after) = shared.responses_summary_with_revision();
        assert_eq!((summary.epoch_count, summary.temporary_epoch_count), (0, 1));
        assert!(after > before);
        assert_eq!(shared.responses_summary(), summary);
        let rows: i64 = shared
            .store
            .read(|c| {
                c.query_row("SELECT COUNT(*) FROM response_epochs", [], |r| r.get(0))
                    .map_err(StoreError::from)
            })
            .expect("count");
        assert_eq!(rows, 0, "nothing in the settings file");

        shared.install_responses();
        assert!(crate::responses::installed_temporary_responses().is_some());
        assert_eq!(
            crate::responses::responses_summary().temporary_epoch_count,
            1
        );
        let nslc = qn_core::Nslc::new("TW", "TMPS", "", "HHZ");
        assert!(crate::responses::lookup_response_hit(&nslc, 1_600_000_000.0).temporary);
        drop(shared);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
