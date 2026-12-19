# NEIC regional models (`tests/neic_parity.rs`, `examples/iasp91_table.rs`)

## `neic_taup_first_arrivals.csv`

ObsPy TauP's first P (the earliest of p, P, Pg, Pn, Pdiff) and S (s, S, Sg,
Sn, Sdiff) for a receiver at the surface, through the USGS NEIC regional
models the catalogue bundles (`assets/traveltime/regional/usa/wus.mod.gz`,
`cus.mod.gz`, `ogs.mod.gz`, `regional/italy/cia.mod.gz`), at source depths
0, 6, 10, 20, 30, 50, 100, 200, 400 and 600 km and distances 10, 20, 30,
50, 70, 100, 150, 200, 300, 400, 500, 700, 1000, 1300, 1600 and 2000 km —
nodes of the regional tables, so the test reads them without interpolating
(160 rows per model, 640 in all). Columns:
`model,depth_km,distance_km,p_s,p_phase,s_s,s_phase`, times to 1 ms; an
empty time where TauP's rays leave a shadow (27 S rows of CUS and OGS).

Each model's `.mod` file (radius, density, vpv, vph, vsv, vsh, eta, Q) is
turned into a TauP `.nd` file (depth = 6371 km − radius, vpv, vsv,
density; linear between rows, repeated depths for discontinuities) in a
temporary directory and built with `obspy.taup.taup_create.build_taup_model`.

Made on 2026-12-19 with ObsPy 1.5.2 (Python 3.13), offline, from the
repository root:

```sh
<venv>/bin/python -I crates/qn-velocity/tests/fixtures/neic/make_neic_taup.py
```

The test compares the catalogue's NEIC tables with the earlier of TauP and
the Moho head wave it computes itself (TauP gives no Sn under the CUS and
OGS mantles, whose S slowness r/v grows with depth below the Moho, so that
no ray turns there; the tables carry the head wave) and pins the mean and
largest differences per model and phase.

## `ak135.mod.gz`

NEIC's AK135 in the same format (`models/mak135.mod` of
https://code.usgs.gov/ghsc/neic/algorithms/neic-traveltime, US public domain
and CC0 1.0; gzip-compressed with `gz::compress`, contents unchanged). The
generator's test traces it as it traces the bundled NEIC profiles and
compares the result with the catalogue's AK135 table
(`assets/traveltime/global/ak135.tt.gz`, traced from AK135's published
nodes): NEIC's file and the published model agree.
