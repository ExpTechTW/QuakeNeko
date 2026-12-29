# Data of the tsunami simulation

Four scripts build the files of [`data/tsunami/`](../../../data/tsunami/README.md), which tells what the
files hold, where they come from and how exact they are.

| Script | Builds | Input | Takes |
|---|---|---|---|
| `depth.py` | `gebco-2026-*.bin` | `GEBCO_2026.nc`, the ice surface elevation in NetCDF from [gebco.net](https://www.gebco.net/data-products/gridded-bathymetry-data) (4 GB zipped, 7 GB) | half a minute |
| `slab.py` | `slab2.bin.gz` | the 81 files `*_slab2_{dep,dip,str}_*.grd` in `strec/data/slabs` of [usgs/strec](https://github.com/usgs/strec) | a second |
| `zones.py` | `zones.tsv.gz` | the shape file of the tsunami forecast areas (津波予報区) from [JMA's GIS data](https://www.data.jma.go.jp/developer/gis.html), and `assets/map/basemap.bin` | seconds |
| `stations.py` | `stations.tsv.gz` | `ioc.json`, `dart.xml` and `jma_tide.html`; their addresses are at the top of the script | a second |

The scripts do not use the network. They need numpy, scipy, netCDF4 and pyshp; `stations.py` needs
nothing. Keep them and the downloads outside the repository:

```bash
python3 -m venv DIR/py
DIR/py/bin/pip install numpy scipy netCDF4 pyshp
DIR/py/bin/python -I tool/data/tsunami/depth.py DIR/GEBCO_2026.nc
DIR/py/bin/python -I tool/data/tsunami/slab.py DIR/slabs
DIR/py/bin/python -I tool/data/tsunami/zones.py DIR/zones.shp
DIR/py/bin/python -I tool/data/tsunami/stations.py DIR/stations
```

Every script prints the size and what it counted; `depth.py` also the error against GEBCO. The same
input gives the same bytes with the same zlib.

When the content of a file changes, give it a new name in the script and in
`crates/qn-tsunami/src/world.rs`, with its size and checksum, and leave the old file where it is. This
prints both for every file; the checksum is a CRC-32, and a test compares the list with the files:

```bash
python3 -c 'import sys, zlib
for name in sys.argv[1:]:
    data = open(name, "rb").read()
    print(name, len(data), hex(zlib.crc32(data)))' data/tsunami/*.*
```

`depth.py --check crates/qn-tsunami/tests/fixtures/gebco_cells.tsv` writes the cells that the test of the
reader compares with.
