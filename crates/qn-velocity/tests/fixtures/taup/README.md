# TauP first arrivals (`tests/taup_parity.rs`)

`taup_first_arrivals.csv`: ObsPy TauP's first P (phase group `ttp`) and S
(`tts`) for a receiver at the surface, in TauP's IASP91 and AK135 models, at
source depths 0, 10, 33, 80, 150, 300 and 600 km and distances 0.5–30° every
0.25° plus 32.5–95° every 2.5° (2030 rows, about 70 KB). Core phases (any
name with K: PKP, PKiKP, PKIKP, SKS, SKIKS) are left out, as in the tables;
beyond about 82° SKS arrives before S, and S is still the one written.
Columns: `model,depth_km,delta_deg,p_s,p_phase,s_s,s_phase`, times to 1 ms.

Made on 2026-12-19 with ObsPy 1.5.2 (Python 3.13), offline, from the
repository root:

```sh
<venv>/bin/python -I crates/qn-velocity/tests/fixtures/taup/make_taup.py
```

The test compares `assets/traveltime/global/iasp91.tt.gz` and `ak135.tt.gz`
(written by `crates/qn-velocity/examples/iasp91_table.rs`) with it and pins
the mean and largest errors per model and phase.

# TauP depth phases (`tests/depth_phases.rs`)

`taup_depth_phases.csv`: ObsPy TauP's travel times in its AK135 model of P
(the earliest arrival of the phase "P"), pP and sP for a receiver at the
surface, at source depths 10, 33, 80, 150, 300 and 600 km and distances
25–95° every 2.5° (174 rows, about 5 KB). Where TauP lists several
arrivals of a phase (an upper-mantle triplication, or two equal ones where
a branch ends, as pP at 25° from 600 km) the earliest is written, as the
table holds; every row has all three. Columns:
`depth_km,delta_deg,p_s,pp_s,sp_s`, times to 1 ms.

Made on 2026-12-22 with ObsPy 1.5.0 (NumPy 2.5.1, Python 3.13.18), offline,
from the repository root:

```sh
<venv>/bin/python -I -B crates/qn-velocity/tests/fixtures/taup/make_depth_phases.py
```

ObsPy 1.5.0, not the 1.5.2 of `taup_first_arrivals.csv`: the 1.5.2
environment had lost its Python sources, and 1.5.0 was the one at hand.
Its AK135 is the same: it reproduces `taup_first_arrivals.csv`'s AK135 P
to 0.5 ms (the file's rounding) at the 42 rows tried (0–600 km; 1, 10, 20,
25, 50 and 95°).

The test compares `assets/traveltime/global/ak135_depth_phases.tt.gz`
(written by `crates/qn-velocity/examples/iasp91_table.rs -- ak135_depth_phases`)
with it and pins the mean and largest errors of P, pP, sP, pP − P and
sP − P.
