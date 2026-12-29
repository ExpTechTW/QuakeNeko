# Data of the tsunami simulation

The app downloads these files once from this folder on GitHub and keeps them in its cache
(`qn_net::ensure_files`); a checkout copies them. They are not part of the installer.
`qn_tsunami::World::open` reads them, and `qn_tsunami::world::PACKS` lists them with their sizes and
checksums. A file in the cache that does not agree with the list is fetched again.

| File | Holds | From | Licence |
|---|---|---|---|
| `gebco-2026-4min.bin` (4.6 MB) | depth of the whole Earth in cells of 4′ | GEBCO_2026 grid | public domain |
| `gebco-2026-1min-west-pacific.bin` (6.7 MB) | depth of 90–180° E, 20° S – 60° N in cells of 1′ | same | same |
| `slab2.bin.gz` (0.37 MB) | depth, strike and dip of the 27 slabs of Slab2 at nodes every 0.1° | [Slab2](https://doi.org/10.5066/F7PV6JNV), from [usgs/strec](https://github.com/usgs/strec) | public domain (USGS) |
| `stations.tsv.gz` (27 kB) | 239 tide gauges of Japan, 974 of the world, 80 DART buoys | see below | see below |
| `zones.tsv.gz` (41 kB) | the coast of the 66 tsunami forecast areas of Japan and the 6 of Taiwan | see below | see below |

[`tool/data/tsunami/`](../../tool/data/tsunami/README.md) builds all of them.

**A file never changes under its name.** An older version of the app looks for the file and the size
it knows. New content gets a new name, and the old file stays.

## Credits

- GEBCO Compilation Group (2026) GEBCO 2026 Grid
  ([doi:10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa](https://doi.org/10.5285/4f68d5c7-45eb-f999-e063-7086abc036fa)).
  Its terms ask for this acknowledgement wherever results are shown. GEBCO, the IHO and the IOC do not
  endorse this use of it. **Not to be used for navigation or for any other purpose involving safety at sea.**
- Hayes, G. P., Moore, G. L., Portner, D. E., Hearne, M., Flamme, H., Furtney, M. & Smoczyk, G. M.
  (2018). Slab2, a comprehensive subduction zone geometry model. *Science* 362, 58–61.
- Tide gauges and forecast areas of Japan: website of the Japan Meteorological Agency (気象庁ホームページ),
  edited, under its [terms of use](https://www.jma.go.jp/jma/kishou/info/coment.html).
- Other tide gauges: Flanders Marine Institute (VLIZ) & Intergovernmental Oceanographic Commission (IOC),
  [Sea level station monitoring facility](https://www.ioc-sealevelmonitoring.org),
  [doi:10.14284/482](https://doi.org/10.14284/482).
- DART buoys: [NOAA National Data Buoy Center](https://www.ndbc.noaa.gov), public domain.
- The areas of Taiwan are those of the Central Weather Administration's rules for tsunami bulletins
  (海嘯資訊發布作業說明, 2014). Their lines come from the townships in `assets/map/basemap.bin`.

## Depth

A cell is sea when at least half of it is; its depth is the mean of its sea, and the height of a cell of
land the mean of its land, cut at 100 m. A cell with 3/8 to 1/2 of sea is also sea when the water in it
joins two seas that do not touch beside it: this keeps the Akashi Strait and the Øresund open. At 4′ the
Dardanelles, the Bosphorus and the Strait of Magellan stay closed, and an island smaller than half a cell
is not there.

Compared with the means of GEBCO, for water of 10 m and more:

| | 4′ | 1′ |
|---|---|---|
| greatest error of the speed of a long wave | 0.35 % | 0.34 % |
| its root mean square | 0.15 % | 0.15 % |
| greatest error of a depth below 10 m | 0.07 m | 0.07 m |

A file is a header, the length of every tile, and the tiles from the south-west, row by row. All numbers
are little-endian.

| Bytes | Header |
|---|---|
| 0–3 | `QNDP` |
| 4–13 | five 16-bit numbers: version 1, cells per degree, cells on a side of a tile, tiles from west to east, tiles from south to north |
| 14–29 | four 32-bit floats: step and scale of the sea, step and scale of the land |
| 30–37 | two 32-bit numbers: first column from 180° W, first row from 90° S |

A tile is one zlib stream. It holds a level for every cell: the depth is scale · sinh(level · step), with
the numbers of the sea when the level is above 0 and those of the land otherwise. Of a level its difference
from a guess is stored: the median edge predictor of JPEG-LS on the neighbours to the west, south and
south-west (the first row uses the west alone, the first column the south, the first cell 0). The
differences are folded (0, −1, 1, −2, … are 0, 1, 2, 3, …). One that is 255 or more is stored as 255 and
again in full. They lie in 14 streams, by the sum of |west − south-west| and |south − south-west|, whose
limits are in both programs. The tile begins with the 14 lengths, then come the streams, one byte for a
cell, then the large differences in 16 bits.

## Slabs, stations and zones

- `slab2.bin.gz` begins with `QNSL` and six 16-bit numbers: version 1, nodes per degree, steps per
  kilometre of depth, per degree of strike, per degree of dip, number of slabs. Every slab has its code in
  four bytes, west and south in nodes (32 bits), columns and rows (16 bits), one bit per node that tells
  whether there is a slab, and depth, strike and dip of the nodes that have one: the folded differences from
  node to node, low bytes, then high bytes. Kilometres and degrees are exact to 0.05 km, 0.5° and 0.1°.
- `stations.tsv.gz` is a table with a line of column names. Where JMA and the IOC list the same gauge
  (closer than 3 km), JMA's place and name are kept and the IOC's name is the English one. A buoy of the IOC
  within 40 km of one of NOAA is the same buoy, and NOAA's place is kept.
- `zones.tsv.gz` is a table too. A line is a list of whole numbers: longitude and latitude of the first point
  in 0.001°, then the steps to the next points. Lines are within 0.004° of the original; rocks and
  breakwaters smaller than 0.01° are left out. The English names are translations of this project.
