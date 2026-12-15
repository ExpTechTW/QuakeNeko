# 2026-11-08 13:50 UTC local earthquake

Recorded once from EarthScope on 2026-11-08. A local earthquake is visible near 13:50:40 UTC on these stations. It is too small for the USGS catalogue (a USGS event query for 2026-11-01 through 2026-11-08, M ≥ 3, over Taiwan has nothing for it).

## Files

- `waveforms.mseed` — miniSEED 2, Steim2, 512-byte records. The dataselect reply was decoded and rewritten with `qn_mseed::write_traces(..., Encoding::Steim2, 512)`, clipped to the request window.
- `stations.xml` — FDSN StationXML (`level=channel`) for the same stations and `BH` channels, including coordinates. The station query also returned `TW.TATO` and `IU.TATO` location `10`; those channels are not in this fixture.

Together the two files are about 365 KB.

## How they were fetched

Dataselect, `POST https://service.earthscope.org/fdsnws/dataselect/1/query` with `Content-Type: text/plain`:

```
TW SSLB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW YHNB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW YULB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW TPUB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW TWGB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW NACB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
TW KMNB -- BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
IU TATO 00 BH? 2026-11-08T13:47:00.000000 2026-11-08T13:54:00.000000
```

StationXML, `level=channel`, the same networks, stations, `cha=BH?`, and window:

`https://service.earthscope.org/fdsnws/station/1/query?net=TW,IU&sta=SSLB,YHNB,YULB,TPUB,TWGB,NACB,KMNB,TATO&cha=BH?&level=channel&format=xml&starttime=2026-11-08T13:47:00&endtime=2026-11-08T13:54:00`

## Channels and coordinates

TW channels are `BHE`/`BHN`/`BHZ` at 20 Hz with an empty location. `IU.TATO` location `00` is `BH1`/`BH2`/`BHZ` at 40 Hz. Latitude and longitude are the station coordinates from the StationXML; elevation is metres.

| Net | Sta | Lat °N | Lon °E | Elev m |
|---|---|---:|---:|---:|
| IU | TATO | 24.9735 | 121.4971 | 160 |
| TW | KMNB | 24.4638 | 118.3882 | 54 |
| TW | NACB | 24.1738 | 121.5947 | 130 |
| TW | SSLB | 23.7876 | 120.9540 | 450 |
| TW | TPUB | 23.3005 | 120.6296 | 370 |
| TW | TWGB | 22.8177 | 121.0799 | 195 |
| TW | YHNB | 24.6695 | 121.3757 | 785 |
| TW | YULB | 23.3925 | 121.2971 | 340 |
