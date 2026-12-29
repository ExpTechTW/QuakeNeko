# Test data of qn-tsunami

The tests also read the packs in [`data/tsunami/`](../../../../data/tsunami/README.md) themselves.

| File | Holds | Made with |
|---|---|---|
| `gebco_cells.tsv` | 400 random cells of each depth pack with their mean depth in the GEBCO_2026 grid, before it is rounded for the pack; land is cut at 100 m | `tool/data/tsunami/depth.py GEBCO_2026.nc --check` |
| `slab2_nodes.tsv` | three random nodes of each of the 27 grids of Slab2 with depth, strike and dip | numpy and netCDF4, from the `.grd` files that `tool/data/tsunami/slab.py` reads: nodes at whole tenths of a degree that lie below sea level |
