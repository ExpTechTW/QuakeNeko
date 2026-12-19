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
