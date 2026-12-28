//! SeedLink, FDSN and SNTP clients.
//!
//! - [`seedlink`]: a threaded SeedLink 4 and 3 client ([`spawn`]) streaming
//!   [`qn_core::Trace`]s over a channel with keepalive, reconnect and resume,
//!   plus [`list_stations`] / [`list_streams`] (`INFO STATIONS|STREAMS`).
//! - [`fdsn`]: a blocking FDSN client ([`FdsnClient`]) for `fdsnws-station`
//!   (text and StationXML with poles and zeros), `fdsnws-dataselect` (bulk
//!   POST, decoded with `qn-mseed`) and `fdsnws-event` (text).
//! - [`syngine`]: the IRIS Synthetics Engine ([`SyngineClient`]): Instaseis
//!   synthetic seismograms, which the W phase reads its Green's functions off.
//! - [`gebco`]: depths of the sea from GEBCO's public server, in tiles.
//! - [`repo_files`]: data files of this repository that the app downloads once.
//! - [`sntp`]: an SNTPv4 client and [`sntp::NetClock`], a shared clock
//!   disciplined to network time ([`sntp::EXPTECH_NTP`]).
//!
//! ```no_run
//! use qn_net::{EARTHSCOPE_FDSN, FdsnClient, SeedLinkConfig, SeedLinkEvent, StationQuery,
//!              StreamRequest, spawn, DEFAULT_SEEDLINK};
//!
//! let client = FdsnClient::new(EARTHSCOPE_FDSN);
//! let q = StationQuery { network: Some("TW".into()), channel: Some("BH?".into()), ..Default::default() };
//! let stations = client.stations(&q).unwrap();
//! println!("{} stations", stations.len());
//!
//! let cfg = SeedLinkConfig::new(DEFAULT_SEEDLINK, vec![StreamRequest::new("IU", "ANMO", &["00BHZ"])]);
//! let sl = spawn(cfg);
//! for ev in sl.events.iter().take(5) {
//!     if let SeedLinkEvent::Data(t) = ev {
//!         println!("{} {} samples", t.nslc, t.len());
//!     }
//! }
//! sl.join();
//! ```

mod download;
pub mod fdsn;
pub mod gebco;
pub mod global_stations;
pub mod repo_files;
pub mod seedlink;
pub mod selector;
mod slinfo;
pub mod sntp;
mod stationxml;
pub mod syngine;
mod text;
pub mod waveserver;

pub use fdsn::{
    Area, DataRequest, DataselectReply, EARTHSCOPE_FDSN, EventQuery, EventSummary, FdsnClient,
    FdsnError, Level, OrderBy, StationQuery, USER_AGENT, USGS_FDSN,
};
pub use gebco::{Gebco, GebcoError, GebcoTile, TILE_BYTES};
pub use global_stations::{
    GLOBAL_STATIONS_FILENAME, GlobalStationCatalog, GlobalStationEntry, global_catalog,
    lookup_global_station, search_global_stations, set_global_catalog, spawn_global_catalog_loader,
};
pub use repo_files::{RepoFile, TSUNAMI_FILES_URL, ensure_files};
pub use seedlink::{
    DEFAULT_SEEDLINK, EARTHSCOPE_SEEDLINK, Protocol, ResumePoint, SeedLinkConfig, SeedLinkConn,
    SeedLinkError, SeedLinkEvent, SeedLinkHandle, StreamRequest, list_stations, list_streams,
    list_streams_keep_conn, spawn, spawn_with_conn,
};
pub use selector::StreamFilter;
pub use slinfo::{StationInfo, StreamInfo, parse_info_stations, parse_info_streams};
pub use sntp::{
    ClockStatus, DEFAULT_SAMPLES, DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, FALLBACK_NTP, NetClock,
    NetClockHandle, SntpError, SntpResult, SntpSample, ntp_to_unix, query, sync, unix_to_ntp,
};
pub use stationxml::parse_station_xml;
pub use syngine::{PREM_A_10S, SyngineClient, SyntheticRequest};
pub use text::{parse_event_text, parse_station_text};
pub use waveserver::{
    DEFAULT_WAVESERVER_PORT, WaveMenuEntry, WaveServerClient, WaveServerError, WaveServerSession,
};
