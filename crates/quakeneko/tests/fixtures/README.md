# Recorded Taiwan fixtures

Fetched once from EarthScope and USGS on 2026-11-08. These are archive records, not synthetic samples.

- `taiwan.mseed` — Steim2 miniSEED, 2026-11-07T12:00:00Z through 12:03:00Z (about three minutes):
  - `TW.NACB`, `TW.SSLB`, `TW.YULB`, `TW.TPUB` channels `BHE`/`BHN`/`BHZ` at 20 Hz
  - `IU.TATO.00.BH1`/`BH2`/`BHZ` at 40 Hz
  - dataselect: `https://service.earthscope.org/fdsnws/dataselect/1/query`
- `station.txt` — FDSN station service, `format=text`, `level=channel`, `net=TW,IU`, `sta=NACB,SSLB,YULB,TPUB,TATO` (the `sta=TATO` query also returns `TW.TATO`)
- `station.xml` — the same query as StationXML, `level=channel`
- `usgs_events.txt` — USGS FDSN event text, 2026-11-01 through 2026-11-08, magnitude at least 3, latitude 21–26.5, longitude 119–123

The four files together are under 0.5 MB.
