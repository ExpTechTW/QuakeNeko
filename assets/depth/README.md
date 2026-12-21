# Default-depth grid

`default_depth_0p5.csv.gz` gives, on a 0.5° × 0.5° grid, the median depth of
past earthquakes in each cell: the depth to hold an event at when its stations
cannot resolve the depth, by region, instead of the conventional 33 km
everywhere. `qn_pipeline::default_depth::DefaultDepthGrid` reads it (compiled
into the binary, parsed once on first use).

## Method

The International Seismological Centre's default-depth grid (Bondár, I. and
Storchak, D. (2011), *Improved location procedures at the International
Seismological Centre*, Geophys. J. Int. 186, 1220–1244,
doi:[10.1111/j.1365-246X.2011.05107.x](https://doi.org/10.1111/j.1365-246X.2011.05107.x)):
the grid is "defined on a 0.5° × 0.5° grid as the median of all depths in the
cell, provided there were at least five events in the cell and the 75–25 %
quartile range was less than 100 km". ISC built theirs from EHB depths
constrained by depth phases; this one is built the same way from the USGS
catalogue, with the fixed depths filtered out as well as the CSV allows.

## How it was made

```bash
python3 -I tool/data/default_depth/build.py --cache DIR
```

(`tool/data/default_depth/README.md`). The script downloads the USGS ANSS
Comprehensive Catalog (ComCat) from the USGS FDSN event service,
`https://earthquake.usgs.gov/fdsnws/event/1/query?format=csv&eventtype=earthquake&minmagnitude=4.0&starttime=…&endtime=…&orderby=time-asc`,
for 1973-01-01T00:00:00 to 2026-01-01T00:00:00, worldwide, one year per query
(2025, with more than 18000 events, one month per query): 64 chunks, 518011
events (no duplicates by id), retrieved 2026-12-21. A rerun from the same cache
gives the same file, byte for byte.

### Filter

ComCat's CSV columns are `time, latitude, longitude, depth, mag, magType, nst,
gap, dmin, rms, net, id, updated, place, type, horizontalError, depthError,
magError, magNst, status, locationSource, magSource`. None of them says
whether a depth was fixed (the depth type is only in the QuakeML and GeoJSON
detail). The rules, in order:

| rule | events dropped |
|---|---:|
| depth within ±0.05 km of 0, 5, 10, 33 or 35 km (fixed or default depths) | 224308 |
| `depthError` exactly 0: a held depth (these sit at 10, 35, 15, 30, 20, 25, … km) | 1375 |
| `depthError` missing and depth within ±0.05 km of 15, 20, 25, 30 km or a multiple of 50 km (50–750): geophysicist-assigned depths of the old NEIC PDE solutions | 14913 |
| depth deeper than 750 km | 0 |
| no coordinates or depth, not an earthquake, below M 4.0 | 4 |

**277411 events are used**, 64537 of them without a `depthError` (mostly NEIC
solutions before 2015, whose free depths carry none).

The third rule comes from the depth histogram of the events without a
`depthError`: those round depths stand far above the depths 1–2 km either
side (30 km: 4613 events against about 280; 100 km: 1813 against about 80;
600 km: 1412 against about 10; 15, 20 and 25 km: 2–3 times). Among events
with a `depthError`, beyond the rules above, only 15 and 20 km stand slightly
out (about 1.3 times); they are kept. Without this rule the grid would have
6704 cells, and 79 of the cells both versions share would move by more than
10 km, mostly around the Andaman and Nicobar Islands, Sumatra and Tonga–Fiji
(24 of them had a median at one of those round depths, 16 at 30 km).

### Grid

Cell (i, j) covers latitudes [−90 + 0.5 i, −90 + 0.5 (i + 1)) and longitudes
[−180 + 0.5 j, −180 + 0.5 (j + 1)); 90° N falls in the last row and 180° E is
180° W. A cell is kept when it has at least 5 events and an interquartile
range Q75 − Q25 under 100 km (quartiles by linear interpolation between order
statistics, numpy's default).

## Format

Gzip without a time stamp or file name. `#` comment lines (source, query,
retrieval date, filter rules, licence, citation), the header, then one row per
kept cell, sorted by latitude, then longitude:

```
lat_center,lon_center,depth_km,n,iqr_km
24.25,121.75,23.2,427,19.5
```

centre in degrees, median depth in km below sea level (0.1 km), event count,
interquartile range in km (0.1 km).

## Coverage

6571 cells kept, holding 249648 events, out of 15858 cells with at least one
event (8912 had fewer than 5, 375 an interquartile range of 100 km or more).
By median depth: 2707 cells shallower than 40 km, 1622 at 40–70 km, 1758 at
70–300 km and 484 at 300 km or deeper. 54146 bytes gzip (171901 bytes of
text).

Examples: the Hindu Kush nest (36.5° N, 70.8° E) 197.3 km; the Tonga slab
(21° S, 178° W) 496.2 km; east of Hualien (24.0° N, 121.7° E) 23.2 km; east of
Hokkaido (42.9° N, 146.5° E) 41.3 km; the Philippines (13° N, 125° E) 32.2 km;
the open central Pacific (10° N, 150° W) has none.

Where a point's cell is missing, `DefaultDepthGrid::lookup` falls back to the
event-count-weighted median of the cells around it (3 × 3), when they hold
at least 5 events together and do not disagree by 100 km or more.

## Licence

USGS ComCat, public domain (U.S. Government work). Method: Bondár & Storchak
(2011), above.
