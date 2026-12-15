//! SeedLink, FDSN and SNTP clients.
//!
//! - [`seedlink`]: a threaded SeedLink v3 client ([`spawn`]) streaming
//!   [`qn_core::Trace`]s over a channel with keepalive, reconnect and resume,
//!   plus [`list_stations`] / [`list_streams`] (`INFO STATIONS|STREAMS`).
//! - [`fdsn`]: a blocking FDSN client ([`FdsnClient`]) for `fdsnws-station`
//!   (text and StationXML with poles and zeros), `fdsnws-dataselect` (bulk
//!   POST, decoded with `qn-mseed`) and `fdsnws-event` (text).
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

pub mod fdsn;
pub mod global_stations;
pub mod seedlink;
pub mod selector;
mod slinfo;
pub mod sntp;
mod stationxml;
mod text;
pub mod waveserver;

pub use fdsn::{
    Area, DataRequest, DataselectReply, EARTHSCOPE_FDSN, EventQuery, EventSummary, FdsnClient,
    FdsnError, IRIS_FDSN, Level, OrderBy, StationQuery, USER_AGENT, USGS_FDSN, dataselect_body,
    encode_query_value,
};
pub use global_stations::{
    GLOBAL_STATIONS_FILENAME, GLOBAL_STATIONS_URL, GlobalStationCatalog, GlobalStationEntry,
    global_catalog, lookup_global_station, query_global_stations_in_bounds, search_global_stations,
    set_global_catalog, spawn_global_catalog_loader,
};
pub use seedlink::{
    DEFAULT_SEEDLINK, EARTHSCOPE_SEEDLINK, IRIS_SEEDLINK, SeedLinkConfig, SeedLinkConn,
    SeedLinkError, SeedLinkEvent, SeedLinkHandle, StreamRequest, list_stations, list_streams,
    list_streams_keep_conn, spawn, spawn_with_conn,
};
pub use selector::{StreamFilter, StreamPattern, glob_match};
pub use slinfo::{StationInfo, StreamInfo, parse_info_stations, parse_info_streams};
pub use sntp::{
    ClockStatus, DEFAULT_SAMPLES, DEFAULT_SYNC_INTERVAL, EXPTECH_NTP, FALLBACK_NTP, NetClock,
    NetClockHandle, SntpError, SntpResult, SntpSample, ntp_to_unix, query, sync, unix_to_ntp,
};
pub use stationxml::parse_station_xml;
pub use text::{parse_event_text, parse_station_text};
pub use waveserver::{
    DEFAULT_WAVESERVER_PORT, WaveMenuEntry, WaveServerClient, WaveServerError, parse_menu_scnl,
    parse_tracebuf2_stream, parse_winston_metadata,
};
