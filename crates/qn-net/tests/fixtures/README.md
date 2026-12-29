# qn-net test fixtures

Fetched once on 2026-11-07 with `curl -A "QuakeNeko/0.1"` (public services,
no credentials). Tests never touch the network except the `#[ignore]`d live
smoke tests.

## FDSN (`fdsn/`)

| file | source |
|---|---|
| `station_channel.txt` | `https://service.earthscope.org/fdsnws/station/1/query?network=IU,TW&station=ANMO,NACB&channel=BH?&starttime=2024-04-02&endtime=2024-04-03&level=channel&format=text` (unmodified) |
| `station_station.txt` | `https://service.earthscope.org/fdsnws/station/1/query?network=TW&level=station&format=text` (unmodified; LYUB/MATB have several epochs) |
| `anmo_response.xml` | `https://service.earthscope.org/fdsnws/station/1/query?network=IU&station=ANMO&location=00&channel=BHZ&starttime=2024-04-02&endtime=2024-04-03&level=response&format=xml` (unmodified, 9 KB, ISO-8859-1 declared) |
| `usgs_events.txt` | `https://earthquake.usgs.gov/fdsnws/event/1/query?starttime=2024-01-01&endtime=2024-06-01&minmagnitude=6.8&orderby=time-asc&format=text` (unmodified; includes the 2024-04-02 Hualien Mww 7.4, `us7000m9g4`) |
| `anmo_bhz_4rec.mseed` | first 2048 bytes (4 Steim-2 records) of `crates/qn-mseed/tests/fixtures/anmo_bhz.mseed` (EarthScope dataselect, IU.ANMO.00.BHZ 2024-04-02T23:58:00) |

Notes found while fetching: `service.iris.edu` 301-redirects to
`service.earthscope.org`; neither serves `fdsnws-event` any more (404), USGS
does; USGS returns an empty body for `eventid=` queries in `format=text`.

## GEBCO (`gebco/`)

| file | source |
|---|---|
| `hualien.dods` | fetched on 2026-12-29 from `https://dap.ceda.ac.uk/thredds/dodsC/bodc/gebco/global/gebco_2026/ice_surface_elevation/netcdf/GEBCO_2026.nc.dods?elevation[27348:1:27387][72372:1:72411]` (unmodified): 40 × 40 cells at Hualien, land and sea; equal to the NetCDF file that GEBCO distributes |

## SeedLink (`seedlink/`)

Captured from `rtserve.earthscope.org:18000` (RingServer 4.5.6, which answers
`HELLO` with `SeedLink v4.0 (RingServer/4.5.6) :: SLPROTO:4.0 SLPROTO:3.1 CAP WS:13`
/ `EarthScope Ring Server`; `rtserve.iris.washington.edu` no longer resolves)
with `nc`, sending the v3 commands by hand:

| file | how |
|---|---|
| `anmo_packets.bin` | 5 consecutive raw data packets (`SL` + 6 hex digits + 512-byte Steim-2 record, sequence `F2B9B0`…`F6F0EB`) for `STATION ANMO IU` / `SELECT 00BHZ` / `TIME 2026,11,07,12,30,00 2026,11,07,12,31,00` / `END` |
| `info_packets.bin` | the first two raw `SLINFO *` packets of the `INFO STATIONS` reply (ASCII miniSEED records, `XX.INFO..INF`) |
| `info_stations.xml` | the reassembled `INFO STATIONS` XML (680 KB of packets) trimmed to its header and the `<station>` elements of IU.ANMO, IU.COLA, TW.NACB, TW.SSLB, TW.TPUB |
| `info_streams.xml` | the reassembled `INFO STREAMS` XML (7 MB, 13 806 packets) trimmed to its header and the IU.ANMO, IU.COLA and TW.NACB stations (93 streams) |
| `tw_bhz_records.mseed` | copy of `crates/qn-mseed/tests/fixtures/tw_bhz.mseed` (6 × 512-byte TW.NACB..BHZ records, EarthScope dataselect); the mock server wraps them in `SL` headers |

EarthScope carries no TW `HH?` channels (archive or real time), so TW data
here is `BHZ`.
