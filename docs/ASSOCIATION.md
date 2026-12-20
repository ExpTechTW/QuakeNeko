# Automatic association: likelihood ratio (IPF / Liu & Yamada style)

Audience: anyone changing `qn-pipeline` association, the auto monitor or the
workbench auto-pick. Applies to both paths: the workbench (`qn-engine` `auto.rs`)
and the monitor (`qn-pipeline::realtime`).

## Why

The REAL-style grid counts votes: a candidate scores `Σ prob·(1 − r/2tol)` per
station and phase, and is accepted when it has enough votes, phases and stations
and passes the RMS/ERH/ERZ gate. Counting only sees the picks that fit, never the
stations that should have picked and did not, and it treats a pick on a station that
triggers every 30 s like a pick on a quiet one. On a sparse network it therefore
accepts chance alignments. One such false event: 3 stations, 5 phases, 172 km deep,
next to stations with live data and no arrival.

The methods we follow decide with a likelihood instead:
- Horiuchi et al. (2005, BSSA 95(2)): stations that have not triggered constrain the
  source ("not-yet-arrived").
- Liu & Yamada (2014, BSSA 104(3)): a likelihood built on amplitudes, to separate
  concurrent events.
- Tamaribuchi et al. (2014, Zisin 67(2)), the IPF method used by JMA: it combines P/S
  times, whether each station triggered, and peak amplitudes.
- Zhu et al. (2022, JGR 127): GaMMA, association with time and amplitude.

## What changes and what stays

- **Stays:** the REAL grid generates candidates. Seeds, nodes, `t0`, candidate order
  and the `assoc_parity` goldens are unchanged (gdms-eq's configuration, sites off;
  see "Sites" for co-located stations). Location and rescans stay as they are, but
  for duplicate equations of one site.
  One fix to the grid: a node farther than the 1-D table's 900 km from a station
  (without a 3-D time there) has an infinite time to it, so it neither seeds from
  nor matches that station. The table used to clamp to its 900 km column, which
  let a node in Kyushu match Taiwan P picks.
- **Changes:** whether a located candidate is an earthquake, and which picks are its
  own, are decided by the log-likelihood ratio (LLR) below. Count-only minima are
  removed from the gate: `min_p`, `min_sta`, the phase count, and the sparse 3-station
  / 2-P profile (`AutoLocateConfig::for_network` is gone). What remains is a
  structural floor (at least 3 stations and 4 phases, at least 2 of them P, counted
  in sites: co-located stations are one) and the LLR threshold. RMS/ERH/ERZ become terms of the likelihood instead of hard gates;
  `QualityGate` keeps only `max_rms` = 3 s for diverged solutions (old settings
  files with count fields still parse).
- **REAL votes:** the grid's own minima are lowered to the structural floor
  (`min_p` 2, `min_picks` 4, `min_sta` 3) and every emitted pick votes
  (`min_prob` = `workflow::picker_vote_floor`, the lower picker threshold, 0.2),
  so the grid proposes every candidate the
  likelihood may accept. Its sites are the likelihood's (`site_radius_km` 1 km):
  co-located stations vote once per phase and count once toward `min_p` and
  `min_sta`. Candidate generation is otherwise unchanged: `assoc_parity` runs its
  own fixed configuration (sites off) and stays bit-identical.
- **Workbench grid:** the workbench (`qn_engine::auto::grid_config`) takes Taiwan's box
  widened to 1° around the picked stations within `GRID_STATION_REACH_KM` = 300 km
  of the box's nearest edge; farther stations do not widen it. With no picked station
  that near (a network elsewhere) the grid is the picked stations' box + 1°. The
  monitor keeps Taiwan's box. Until 2026-12-15 the workbench took 1° around every
  picked station: with JP stations up to 2400 km away the box reached 41.8N 143.2E,
  a prior volume 15 times Taiwan's (an Occam factor about 2.5 nats stricter for every
  event) for hypocentres where the TW-H14 1-D model does not hold.
- **Prior support:** the location prior is uniform over the grid box, from the
  surface to the deepest node, and zero outside (`workflow::inside_prior`). A
  solution the locator pulls outside (beyond the box edge, below the deepest
  node, often pinned at the locator's 300 km cap) is not a hypothesis the LLR was
  computed for and is rejected ("outside the grid"). Chance alignments of glitch
  picks fitted by a far, poorly constrained source end up there.

## Picks feeding the associator

The likelihood can only weigh the picks it is given. A study on real EarthScope TW + IU
data (132 station-hours, 18 USGS M3.9–5.5 events; scripts under the session scratchpad
`pickstudy/`) found that the monitor made 64% more picks than a single batch run over
the same data, and that 22% of its picks sat at the high-pass start-up transient of
each cut. The sparse fallback (1.5 Hz, threshold 0.2) was the main source of false
events, and the 0.3 / 0.3 thresholds let continuous noise through: 67% of P picks had
1–8 Hz SNR < 2, while no catalogue pick did. Resampling, the 1 Hz high-pass and the
window stacking were not causes.

Decisions:
1. **Deterministic monitor picking.** Each instrument's PhaseNet windows lie on an
   absolute grid: window `k` starts at `k·D`, with `D` = 1501 samples at 100 Hz =
   15.01 s and length `L` = 3001 samples. Each cycle:
   - preprocessing (detrend, resample, 1 Hz causal high-pass) starts 20 s before the
     first window needed, so the filter has settled;
   - predictions of overlapping windows are averaged per sample, as in batch;
   - a sample is **committed** once the grid window starting at `floor(t/D)·D` is
     complete and 3 s of data follow it (for the SNR);
   - peaks are searched on the stacked curve, and a pick is emitted only when its peak
     lies in `[commit_from, commit_to)` and its trigger has closed before
     `commit_to`; otherwise it waits for the next cycle;
   - then `commit_from = commit_to`. A data gap or time going backwards restarts at the
     new data, plus 20 s.
   - the *hole* a restart leaves (the old data's tail, the gap, the new data's
     pre-roll) is kept and picked as a batch run once its data are in (20 s before
     and after it in one gap-free run, or 30 s after it for the side next to data
     that never came). A late packet is picked when it arrives; around a real gap
     only the model's 2.5 s blinding at each data edge stays unseen. (Added
     2026-12-20: before, every lost or late packet left 40–60 s never picked, the
     largest loss of clear arrivals in the replay below.)

   Picks then do not depend on the cycle cadence (5 s or 30 s give the same picks), and
   no pick sits at a cut edge.
2. **No sparse fallback.** The 1.5 Hz / threshold 0.2 re-pick is removed from the
   monitor (`realtime` fallback pool) and from the workbench (the service's sparse
   fallback). The likelihood replaces what it tried to do.
3. **Thresholds and SNR gate.**
   - P ≥ 0.25 and S ≥ 0.2 (configurable; P 0.5 / S 0.4 until 2026-12-20, see
     "Recall-first picking" below).
   - Every pick must have SNR ≥ 2: the 1–8 Hz peak-amplitude ratio of `[t, t + 3 s]`
     over `[t − 10 s, t − 0.5 s]`, P on Z, S on the N/E vector sum. The SNR is stored on
     the pick.
   - An S within 1 s of a P at the same station: the lower probability one is dropped.
   - `edge_s` is removed: at 2 s it was inside the 2.5 s blinding and did nothing.

   Expected, from the study: noise picks down about 75%, catalogue P recall 95% → 93%,
   S recall limited by the model either way.
4. **Waveform QC.** PhaseNet leaves out an instrument whose vertical the QC finds dead
   or clipped (`QcIssue::excludes_picks`), in the monitor (each cycle, its stream
   paused), the desk's auto-pick and the global stations' picks alike. Baseline drift
   does not exclude: on a short record a near quake's shaking reads as drift (SHUL in
   the 2026-09-28 M5 fixture over its first 75–90 s), and a drifting sensor's few
   picks are the likelihood's to reject.

### Recall-first picking (2026-12-20)

Obvious earthquakes went without picks in live mode. A clear arrival on a healthy
station must be picked; the extra noise picks are the likelihood's and the QC's to
reject, not a strict picker threshold's. Measured by replaying public EarthScope data
(7 TW BH, IU.TATO, JP/PS stations; 11 USGS/EMSC M3.7–5.3 events of 2026-10/11 near
Taiwan, 3 quiet hours of 2026-12) through the live chain as the engine feeds it
(miniSEED records in arrival order, 30–60 s latency), the desk's auto-pick and
加入全球測站's PhaseNet pick (`qn_engine` test `live_replay`, `#[ignore]`).
A clear arrival: 1–8 Hz SNR ≥ 5 at the TW-H14 1-D P (94 P, 46 S). Location error
against the catalogue.

| | before (P 0.5 / S 0.4, vote 0.4) | after (P 0.25 / S 0.2, holes, QC) |
|---|---|---|
| live, clear P picked | 80/94 (85%) | 87/94 (93%) |
| live, clear S picked | 10/46 | 23/46 |
| live, clear P in the declared event | 78/94 | 84/94 |
| live, events declared | 11/11 | 11/11 |
| live, location error median / mean / max | 5.5 / 12.1 / 39.3 km | 7.6 / 10.5 / 27.5 km |
| live, lossy feed (1% records lost, 2% late): clear P / declared | 41/94 / 7 of 11 | 82/94 / 11 of 11 |
| desk, clear P picked / in the event | 83/94 / 79 | 87/94 / 83 |
| desk, clear S picked | 9/46 | 21/46 |
| desk, location error median / mean / max | 5.6 / 11.4 / 36.1 km | 5.6 / 8.2 / 18.0 km |
| global stations under 1000 km (PhaseNet, Z only): clear P / other picks | 79/94 / 7 | 83/94 / 8 |
| quiet hours, picks per station-hour (live / desk) | 0.95 / 1.05 | 1.82 / 1.85 |
| quiet hours, events (live / desk) | 0 / 1 | 2 / 2 |

The quiet hours' events are the same two in live and desk (12-10 18:51 24.63N
121.92E 57 km M2.8; 12-12 04:39 22.88N 122.27E M2.9, which the desk found before
too): P and S at 4–5 stations, RMS 0.14 s; no catalogue that could confirm an M2.8 was
reachable. P 0.2 picked no clear P that 0.25 missed, and SNR ≥ 1.5 none that 2
missed, while both added noise picks and a third quiet event; S 0.2 against 0.25
picked 7 more clear S with the same events (one location, us7000twdk, moved
15 → 22 km on a real TPUB S that the 1-D model puts 1.9 s late). Live locations: 4
events closer, 3 farther by 2–7 km, 4 unchanged. The cost is unchanged: the
same windows run (12 ms a cycle for 13 instruments), plus a batch run over each hole.

### Vertical-only stations in live (2026-12-20)

The monitor took only instruments with three components, so a station that streams
its vertical alone (or lost its horizontals) gave nothing live, while the desk picked
it. The monitor now uses the desk's grouping (`GroupConfig`, `vertical_only: true`)
except `min_coverage 0`: a vertical-only instrument is picked with Z copied to N and
E, for P only (no S from it, `vertical_only_s` false). Per station the monitor takes
the instrument with the most horizontals (`monitor_instruments`), and its stream key
holds the components it has, so a station that gains or loses horizontals starts a
fresh stream. Replay as above, with the horizontals of half the stations (even
indices of the sorted codes), then all, dropped:

| live | 3-C | half, before | half, after | all, before | all, after |
|---|---|---|---|---|---|
| clear P picked | 87/94 | 40/94 | 86/94 | 0/94 | 84/94 |
| events declared | 11/11 | 9/11 | 11/11 | 0/11 | 11/11 |
| location error median / max | 7.6 / 27.5 km | 10.7 / 32.5 | 9.8 / 31.8 | – | 9.4 / 29.0 |
| quiet picks per station-hour | 1.82 | 1.56 (6 stations) | 1.18 | 0 | 0.74 |
| quiet events | 2 | 0 | 2 (the same two) | 0 | 0 |

The desk with the same stations: half 86/94 and 11/11, location 5.9 / 32.8 km; all
85/94 and 11/11, 7.9 / 40.4 km, no quiet event. Without S the locations are a few km
worse. The two quiet events had P and S at 4–5 stations; with every station
vertical-only neither is declared.

### Clear picks left out of their event (2026-12-20)

After recall-first picking, a few clear P were picked but not in their event (live 3,
desk 4). Each was traced through the judge (`QN_LIVEPICK_EXPLAIN=1` in the replay):

1. desk, emsc20261029 TW.YHNB (177 km, P travel 28 s): the pick window. r = +2.38 s
   at the event's origin, tolP 2.35 s; its time term would have been +0.44.
2. live and desk, us6000uezb TW.TPUB (189 km): the pick window. r = +2.55 / +2.61 s
   against 2.34 s; the pick is 0.18 s from the catalogue's 1-D P, the event 12 km off.
3. desk, emsc20261013 TW.YULB: one P per station. The event holds YULB's P 2.74 s
   earlier; this pick (+1.33 s, q 0.37) is a second trigger.
4. live and desk, us7000twdk TW.YULB: one P per station. The event holds YULB's P
   1.99 s earlier, and this pick is outside the window as well (r +1.95, tolP 1.87).
5. live, us6000udef JP.YOJ: one P per station. The event holds YOJ's P 1.47 s
   earlier.

Cases 3–5 are right: the station's arrival is in the event, through its first
trigger, and the replay now counts a station's P in the event within 3 s of the 1-D P
as taken. Cases 1–2 are the window: with gdms-eq's `frac` 0.03 a P window at 28 s of
travel is 2.34 s, while an event located 10–15 km off plus the 1-D model's error
moves a 180–190 km station's prediction by 2.5 s. The windows now grow by
0.045 of the travel time (tolP at 28 s: 2.34 → 2.76 s), so near stations keep tight
windows; raising `tol_p` to 2 s took the same two picks with the same results. A pick
the window now offers still has to bring evidence (`choose_pick`: ℓt + ℓa > 0).

| not taken (live / desk) | 3-C | half | all |
|---|---|---|---|
| before (`frac` 0.03, any second trigger counted) | 3 / 4 | – | – |
| `frac` 0.03, a station's P within 3 s counted | 1 / 2 | – | – |
| after (`frac` 0.045) | 0 / 0 | 0 / 0 | 0 / 2 |

Locations and the quiet hours did not change (live 7.6 / 27.5 km, desk 5.6 / 18.0 km;
the same 2 quiet events, live LLR 10.6 and 10.0). The two left with every station
vertical-only are the desk's: JP.YOJ for emsc20261013 is 3.96 s late (tolP 2.74, its
time term −2.45, rightly left out), and PS.ISG for us7000twdk was in the window at
the final origin (r +3.73, tolP 3.93) but outside at the location the last rescan ran
from.

## Inputs (`Evidence`, built once per association run)

All per station are keyed by `NET.STA`.

- `data_start[s]`, `data_end[s]`, `gaps[s]`: the runs of data of the station's
  vertical channel (start of the first run, end of the last, and the holes between
  runs), from the traces in both paths.
- `noise[s]`: noise level of the Pd measurement on that station, in metres. It is
  the median, over 3 s windows of the station's vertical channel inside the run's
  data, of the peak |displacement|, where displacement uses the same processing as
  `pd.rs` (scalar sensitivity, 0.5 Hz high-pass, integration). Windows within
  [pick − 1 s, pick + 10 s] of any pick on the station are excluded. None when the
  station has no sensitivity, and when the median spread (max − min) of the raw
  counts in a window is below one count: a dead or railed channel (constant counts,
  JP.JSG at 8388611 in 2026-12) has a noise of ~10⁻³⁰ m and would otherwise make
  every quake "certain" to be seen there.
- `pd[pick]`: Pd of each P pick (`pd_one` in `qn-magnitude`, Z component, 3 s window,
  1 s minimum, never past the station's S pick). None when the station has no
  sensitivity or less than 1 s of data after the pick.
- `rate[s][phase]`: background pick rate in picks per second. It is the station's
  picks of that phase over the run's time span (monitor: the pool over the time it
  has been filling since its first data, at most `pool_keep_s`, at least one
  cycle; workbench: the auto-pick window), as `(count + 1) / span`, with a floor of
  1/1800 s⁻¹. It is what makes a pick on a chattering station weak evidence. A
  span longer than the pool's real filling time would understate the rates of a
  monitor that just started.

- `sites`: the co-located stations of the run's station list (see "Sites").

`EvidenceSource` measures all of this once per run from the traces
(`from_traces`, over each station's runs of data, both paths; the sites from the
station index) and gives the per-pick evidence of any pick list (`evidence`); with
no traces (`from_picks`) every picked station counts whenever and only the time
terms and the Occam factor decide (`with_sites` adds the sites; the pipeline does).

## Model

A candidate is a hypocentre `h = (lat, lon, z, t0)` from the locator and a magnitude
`M`. Predicted times: `τP[s] = t0 + TP(h, s)`, `τS[s] = t0 + TS(h, s)`, from the same
travel-time model the locator used. Hypocentral distance: `R[s]`.

**Station set.** A station counts if `data_start[s] ≤ τP[s] − 5 s`,
`data_end[s] ≥ τP[s] + 3 s` and no hole of `gaps[s]` overlaps
`[τP[s] − 5 s, τP[s] + 3 s]`, which means its data covered the moment the P wave
should have arrived. A station whose P has not arrived yet, or that has no data
then, contributes nothing: this is Horiuchi's not-yet-arrived rule. A hole
elsewhere in the record does not matter. (Until 2026-12-15 only one run counted,
the latest in the monitor and the longest in the workbench: one second missing
an hour after a quake, in a six-hour workbench window, took the quake's stations
out with their picks. See "The 2026-12-14 Hualien M4.2" below.)

A station farther than `max_r_km` = 900 km (hypocentral) contributes nothing
either (`NotCounted::OutOfRange`) and takes no pick: that is the reach of the
association grid's 1-D table (`assoc::TABLE_MAX_KM`), and beyond it neither the
times nor the detection model mean anything for a local network.

**Sites.** One vault is often listed under two network codes (G.INU and PS.INU,
KG.TJN and PS.TJN, IU.TATO and TW.TATO): its picks are the same arrivals, and each
copy used to add its own time, amplitude and silence terms and count toward the
floor and REAL's `min_sta`. Stations within `SITE_RADIUS_KM` = 1 km horizontally
and `SITE_ELEV_M` = 100 m in elevation of each other (linked transitively,
whatever their codes; `stations::Sites`, `LikelihoodConfig::site_radius_km` /
`site_elev_m`, 0 = off) are one site, named by its lowest station id. Each site
contributes once:
- per phase, its best associated pick among its counting stations, by probability
  `q`, then SNR, gives the time term and (P) the amplitude term;
- one silence term when no station of the site picked the P, with the largest
  `Pdet` of its counting stations (its most sensitive channel);
- `M` takes one station magnitude per site, the Occam information one row per site
  and phase;
- the structural floor and the rescans' phase count count sites and site phases.

The site's term is listed under the station of its chosen P pick (else S, else its
most sensitive station); its other counting stations are `NotCounted::SameSite`.
Pick ownership stays per station: the event takes both copies' picks (neither can
seed a ghost event), and the workspace keeps them untouched. Location
(`locate::observations`, every locate path) drops exact duplicate equations: of
picks of one site and phase within `DUPLICATE_EQUATION_S` = 0.05 s, one keeps its
weight (the highest, then the first) and the others get weight 0 (residual reported,
not used). Sites are found by position only: copies whose metadata differ by more
than 1 km still count twice, and separate sensors within 1 km (a dense array) count
once.

**Magnitude.** `M` is the median of station magnitudes
`m[s] = Mpd(pd[s], R[s]) = 1.088·log10 pd + 1.673·log10 R + 5.003` over the event's
P picks that have Pd and `R[s] ≤ amp_max_r_km` = 150 km, the Mpd relation's range
(`PdConfig::max_r`), one per site. With none, `M` is None, and the amplitude and non-detection
terms are skipped.

**Terms.** The LLR compares "earthquake h" with "the picks are background
triggers". It is the sum over counting sites (a station alone is its own site) of:

1. *Triggered, time.* For each phase φ with an associated pick at time `t` and
   PhaseNet probability `q` (manual picks use their weight-derived probability,
   as `assoc.rs` does):

   `ℓt = log( q·f(t − τφ) / rate[s][φ] + (1 − q) )`

   - `f(r) = (1 − ε)·N(r; 0, σφ) + ε / (2·tolφ)`, with `ε = 0.05`;
   - `σP = 0.3 + 0.015·TP` s and `σS = 0.5 + 0.025·TS` s, which grow with travel time
     for model error;
   - `tolφ = tol + frac·Tφ` is the rescan tolerance (`tol` 1.5 s for P and 2.5 s for S
     as in gdms-eq, `frac` = `ASSOC_TOL_FRAC` = 0.045, see "Clear picks left out of
     their event").
2. *Triggered, amplitude* (P picks with Pd at `R ≤ 150 km`, when `M` is known):

   `ℓa = log N(log10 pd; log10 Pd_pred(M, R), σa) − log N(log10 pd; log10 noise[s] + 0.3, σn)`

   - `Pd_pred` inverts the Mpd relation;
   - `σa = 0.35`, `σn = 0.3`;
   - a pick at noise amplitude is evidence for noise, and a pick at the predicted
     amplitude is evidence for the earthquake.
3. *Silent* (a counting station within 150 km with no associated P pick, when `M`
   and `noise[s]` are known; farther stations give `Silent { pdet: None }`, 0):

   `ℓm = log(1 − Pdet)`, with `Pdet = (1 − pfail)·Φ((log10 Pd_pred(M, R) − log10(k·noise[s])) / σd)`

   - `k = 3` (the SNR at which the picker reliably triggers), `σd = 0.35`, `pfail = 0.02`;
   - a station silent by chance (a broken channel that still sends data) costs at most
     `log 0.02 ≈ −3.9`;
   - a quiet near station that should have seen a strong P is what rejects the false
     event.
   - S non-detections are not counted.
4. *Occam factor* (Laplace approximation of the marginal likelihood over the
   hypocentre), added once.

   The time terms are evaluated at the best-fitting hypocentre. With 4 free
   parameters, 4–5 arrival times can almost always be fitted, so a good fit of few
   picks is not evidence by itself. The term subtracts that gain:

   `ℓo = ½·log det( Σ ⊘ w wᵀ ) = log( (2π)² · √det Σ / V )`, at most 0

   - `Σ = (J ᵀ diag(σφ⁻²) J + diag(w⁻²))⁻¹ + diag(floor²)` over (east, north,
     depth, origin time): `J` the derivatives of the associated picks' predicted
     times (one row per station and phase), `σφ` the time terms' own spreads
     (`likelihood::laplace_information`, `occam_term_info`);
   - `w` = prior range / `√(2π)` per dimension (ranges: `√area` twice, the depth
     range from the surface to the deepest grid node, the time span): a Gaussian of
     the uniform prior's volume, so a direction the picks do not constrain falls back
     to its prior width and contributes 0;
   - floors (added as model-error variances): 0.5 km, 0.5 km, 1 km, 0.05 s;
   - `V` = grid area (km²) × depth range (km) × time span (s). The time span is the
     association window (the monitor's `window_s`, the workbench's auto-pick
     window), at most `occam_span_s` = 300 s. The bound on false events below is
     per span (`e^−τ` per independent window), and τ was calibrated on the
     monitor's 300 s windows; an uncapped span made a six-hour workbench run
     `log(21600 / 300) = 4.3` nats stricter, and a monitor with a 3600 s window 2.5
     stricter, than the calibration, for the same picks and the same rate of false
     events per hour.
   - Why not the locator's ERH/ERZ: they scale by the residual scatter (0.1 s floor)
     and are undetermined with four phases (no covariance), which left exactly the
     sparse candidates with no penalty; and the full matrix keeps the correlations,
     so an offshore or deep solution that trades distance against origin time is the
     thin sheet it is, not the box of its marginals.
   - Typical values: −7 to −11 for a 4–6 phase alignment far outside the network,
     −12 to −17 for a 3–4 station solution inside it, −19 to −22 for a well-recorded
     event (Taiwan box, 300 s span). A grid widened beyond the box is more negative
     by up to `log(area / Taiwan box)`: about 0.3 for the workbench's grid with
     KMNB and ISG (117.4–125.2E), 2.5–2.7 for the earlier grid around every picked
     station (to 41.8N 143.2E with the JP stations).
   - The locator's ERH/ERZ form (`occam_term`) remains for candidates scored without
     the information matrix (`Candidate::from_origin`).

   This replaces the earlier soft RMS/ERZ penalty. RMS enters through the time terms.

**Decision.** With the Occam factor, the LLR approximates the log Bayes factor of
"earthquake" over "background triggers". The candidate is an earthquake when
`LLR ≥ τ`, the structural floor holds (in sites), the hypocentre lies inside the prior box,
the rescans kept the floor's phase count and the RMS is ≤ 3 s. The default is
`τ = 7` (odds of about 1100 : 1, calibrated below). Under noise alone a Bayes
factor has mean 1, so it exceeds `e^τ` with probability at most `e^−τ` per
independent window: with the monitor's 300 s windows that bounds false events at
about 2 a day for τ = 5 and one in four days for τ = 7.

**Pick ownership.** At each station and phase, among the free picks within `tolφ`,
the event takes the pick with the largest `ℓt (+ ℓa)`, and only if that contribution
is > 0. A pick with a contribution ≤ 0 is left free. After the picks change, the
event is relocated and scored again, at most 2 rounds, and the last scoring decides.
This replaces "the closest free pick" in the rescan and in absorption
(`rescan_matches`, which now takes the event's own picks and the run's evidence):
a pick of probability 0.42 0.05 s from the prediction no longer beats a 0.95 pick
0.35 s off.

**Stations without sensitivity** (ExpTech ET today, global-catalogue-only stations)
contribute only term 1. They need a response to take part in amplitudes and silence.

## Calibration

Fix `τ`, and check `k` and `σd`, on:
- the fixtures: the gdms M5 must stay one event with 23 stations; the two synthetic
  earthquakes must stay two;
- the realtime M5 replay, the noise and dense-glitch tests;
- real replays of EarthScope TW + IU data over windows that contain known catalogue
  earthquakes and quiet hours.

Report the LLR of every accepted and rejected candidate, so that `τ` separates them.

### Calibration result (2026-12)

Data: EarthScope TW (7 stations) + IU.TATO + JP (YOJ, JOW, JMZ), with StationXML
sensitivities; 18 USGS M3.9–5.5 events within 90 km (20 min each), a night
(2026-12-14 18–24 UTC) and a day (2026-12-14 02–08 UTC). The real `Monitor` with the
app's settings (30 s cycles, 300 s window, 600 s pool) and the workbench path
(`auto_pick` + `qn_engine::auto::integrate`) over the same files. A USGS event counts as
detected when an event within 10 s and 50 km is finalized (workbench: created).
"Created/finalized" counts unique events; the night and day events are not in the
USGS catalogue (completeness about M4.5 there).

| τ | pfail | monitor USGS | night created/final | day created/final | other finals in event windows | workbench USGS | workbench night / day |
|---|---|---|---|---|---|---|---|
| 3 | 0.02, 0.05 | 18/18 | 1 / 1 | 1 / 1 | 5 | 18/18 | 1 / 2 |
| 5 | 0.02, 0.05 | 18/18 | 1 / 1 | 1 / 1 | 4 | 18/18 | 1 / 2 |
| **7** | **0.02**, 0.05 | **18/18** | **1 / 1** | **1 / 1** | **3** | **18/18** | **1 / 2** |
| 10 | 0.02, 0.05 | 18/18 | 1 / 1 | 1 / 1 | 2 | 18/18 | 1 / 2 |

Before the likelihood: 12/18 (the release before the picker study: 17/18), night 1,
day 1. pfail changed no outcome (it moves only the silence of near-certain
stations, `log 0.02` vs `log 0.05`); it stays 0.02.

LLR at τ = 7, pfail = 0.02 (monitor):
- the 18 USGS events: 12.4 / 57.0 / 194 (min / median / max) when created, 38.6 /
  63.1 / 353 when finalized; created 59–90 s after origin (median 60 s) at every τ;
- other accepted events: night 20:36:48 23.72N 121.44E 4 km M2.6 (16.7), day
  07:56:32 23.17N 121.65E 24 km M2.8 (14.1 → 17.4), the same two events the
  previous monitor created; in the event windows aftershocks and foreshocks of the
  USGS events (8.1, 9.7, 22.1 finalized; 11.6 withdrawn);
- rejected candidates: 6.0 and 5.3 (3-station, M ≤ 1.7), the rest ≤ 1.9; one at 12.4
  rejected as outside the grid (a late relocation of us6000udef slipping to
  20.95N; the event itself was detected);
- the workbench adds a 25.85N 128.05E M4.2 event off Okinawa (17.2), inside its grid
  widened to the JP stations (outside the workbench grid since 2026-12-15, see
  "Sites and the workbench grid").

The screenshot's false event (2026-12-14 23:56:24, 24.33N 122.51E, 172 km) is no
longer created: the current picker's pool holds two YOJ S picks then. Re-scored with
the previous picker's picks that fit it (YOJ P, YULB P and S, KMNB S; 3 stations, 4
phases) and this build's evidence: LLR −3.0 (relocated) to −3.7 (at the screenshot's
hypocentre) at every cycle; terms YOJ +4.4, YULB +4.2, KMNB +1.5 (S only), silent
NACB −0.26, SSLB −0.24, TWGB −0.11, YHNB −0.09, Occam −12.7, M 3.5. Rejected at every
τ in 3–10; at M 3.5 and 172 km the silent stations' Pdet are only 0.1–0.2, so it is
the Occam factor and the weak S-only station that reject it. Since amplitudes and
silence count only within 150 km (every station is farther from a 172 km source),
it has no `M` and no silent terms: LLR −3.0 (relocated) to −3.9, terms YOJ +3.7,
YULB +4.2, KMNB +1.6, Occam −12.7, still rejected at every cycle.

Re-run 2026-12-15 (runs with gaps, 150 km, 900 km, Occam span 300 s, dead
channels), τ = 7, pfail = 0.02, same data and harness: monitor 18/18, night 1/1, day
1/1, 3 other finals in the event windows; workbench 18/18, night/day 1/2, the same
events as above. Created 59–90 s after origin (median 60 s), unchanged. The LLRs
of real events are lower without the far stations' amplitude terms (monitor
created 16.6 / 45.9 / 198, finalized 28.0 / 49.5 / 197; workbench 14.2 / 52.3 /
187); the workbench's night and day events are higher by the capped span (night
26.0 → 30.3, day 21.7 → 26.0, Okinawa 17.2 → 23.1).

### The 2026-12-14 Hualien M4.2 (workbench, history mode)

2026-12-14 01:23:50 UTC, 23.720N 121.737E, 36.6 km, ML 4.2 (72 stations). A user ran
自動挑選 over about 6 h of history on 41 stations (TW/IU/ET from ExpTech, JP/PS/G/HK/KG
from EarthScope) and got no event. Seven of the 41 lie within 150 km (NACB 64 km to
TATO 146 km), YOJ 158, ISG 267, KMNB 352, JMJ2 383, JOW 744; the other 25 are
780–2400 km away. Replayed from EarthScope (36 stations, 22:00–04:00 UTC):

- the TW/IU picks are clean (NACB, YULB, SSLB, YHNB, TWGB, TPUB P at q 0.66–0.92,
  SNR 12–730, residuals +0.2 to +0.9 s; NACB S; TATO, YOJ, ISG, KMNB, JOW P);
- with the TW/IU data whole, the earlier build found it too (LLR 56). With one second
  missing in each TW/IU record at 01:10, the longest run started after the quake:
  every TW/IU station was "not yet arrived" with its picks in hand, and the
  candidate (11 stations, 13 phases) scored −18.2. Any hole after the quake does
  this; it is the likely cause with the user's ExpTech-relayed TW data, which could
  not be replayed here;
- on top of that it paid for 25 stations it could not have seen: dead or
  glitching JP channels 780 km+ away cost −8.3 in silent terms (JSG railed at
  8388611 counts −3.9, JYT −3.5, JWT −0.9), the six-hour span −4.3.

This build: 69.9 (whole data), 82.1 (with the hole), 76.2 over 2 h (located
23.731N 121.708E 39.5 km), 47.4 with TW/IU without responses. Without TW/IU data
(3 P from YOJ, ISG, JOW) no build can find it. The same run finds the 01:00:04
M3.1 off Hualien (26.5; 17.1 before) and accepts two small events not in USGS or
EMSC and not checked against CWA/JMA: 23:32:52 23.52N 120.69E 4 km M1.9 (3
stations, 2 P 3 S, 14.5) and 23:46:43 36.0N 137.8E M2.1 in central Japan (22.6,
located with the Taiwan 1-D model, two of its four stations co-located: PS.INU
and G.INU). Both changed with sites and the workbench grid (below).

τ = 7 rather than 5: on the real data it only drops a 3-station M1.7 candidate
(LLR 5.3), while the synthetic glitch test (`noise_makes_no_event`: 14 stations
without responses, so time terms only, a glitch per station every 110 s) yields
chance alignments up to 6.5 that τ = 5 accepts. τ = 10 would also drop the M2.4 foreshock
of us6000uezb (8.1).

Known limits: stations without a response contribute time terms only; the Occam
factor depends on the grid area (the workbench's grid, widened to stations within
300 km of Taiwan's box, is slightly stricter); the prior box's edge also cuts real
events whose solutions slip just outside it, and the workbench finds nothing beyond
its grid (central Japan, Okinawa); amplitudes and silence count only within 150 km,
so a candidate whose stations are all farther (deep or offshore) is judged on its
times and the Occam factor alone; sites are found by position (see "Sites").

### Sites and the workbench grid (re-run 2026-12-15)

Same data and harnesses, τ = 7, pfail = 0.02, this build (sites at 1 km / 100 m,
duplicate equations dropped, workbench grid to stations within 300 km):

- monitor: event for event identical (the pickstudy network has no co-located
  stations and the monitor grid did not change): USGS 18/18, night 1/1, day 1/1, 3
  other finals;
- workbench: USGS 18/18 (LLRs up 0–0.8), night/day 1/2 → 1/1: the Okinawa M4.2
  (25.85N 128.05E) lies outside the grid now that JOW (380 km from the box) no
  longer widens it; night 30.3 → 31.0, day 26.0 → 27.0;
- the screenshot false event: unchanged, LLR −3.0 to −3.9 at every cycle;
- the Hualien M4.2 (36 stations, 3-D model): still found, LLR 69.9 → 72.4 over the
  6 h, 82.1 → 84.5 with the hole at 01:10, 76.2 → 78.6 over 2 h, 47.4 → 49.8 with
  TW/IU without responses. All of it is the grid (21–41.8N 117.4–143.2E, 5.7·10⁶ km²
  → 21–26.5N 117.4–125.2E, 4.9·10⁵ km²; Occam −20.6 → −18.1); sites do not touch
  it (at the TATO site only IU.TATO has data). The 01:00:04 M3.1: 26.5 → 29.0;
- 23:32:52 Chiayi M1.9 (3 stations, 2 P 3 S): 14.5 → 16.9, the grid only;
- 23:46:43 central Japan "M2.1": no longer proposed, it lies outside the workbench
  grid. Judged on the old grid with sites it scores 22.6 → 17.2: G.INU and PS.INU
  are one site (3 sites, 3 P 2 S; INU's +6.7 counted once, one Occam row less), M
  2.1 → 1.9, relocated from 8.1 to 11.8 km with one INU equation. Still above τ: its
  stations lie 60–100 km away with nothing silent within 150 km, so the dedup alone
  would not have removed it; the grid does.

## Out-of-network earthquakes (2026-12-20)

The box grid (the station extent plus 1°, or the Taiwan box) cannot hold an earthquake
the network sees from one side. On the 2026-12-18 Hokkaido M7.1 (us7000u727, 401 km
from the nearest public Japanese station) PhaseNet picked P at 7–8 stations and the
associator declared nothing: seeds only reach nodes within 40 s of P, and the tables
stop at 900 km. Worse, a far earthquake's P were often fitted at the box's edge with a
late origin time (a ghost 230–680 km off, origin +26…+79 s).

**Grid.** `AssocGrid::add_outer` (`OuterConfig`) adds columns outside the box out to
1100 km (10°) from the nearest station. The spacing is 0.2°, ×1.5 wherever that stays
under 5 % of the distance (0.2° to 667 km, 0.3° to 1000 km, 0.45° beyond), so a node is
never more than about 4 s of P from the source, inside the P window. Depths 10, 35, 70,
120, 200, 300 km. Times: the regional 1-D model (2 km × 1 km table) to 1000 km
(`REGIONAL_TT_MAX_KM`, the split the locator uses), AK135 beyond, none past 2500 km.
Seeds reach nodes within 150 s of P (P at 1100 km is about 140 s); picks count up to
330 s after the seed. Windows 2 s (P) and 3 s (S) plus 4 % of the travel time: P
residuals against AK135 at the catalogue hypocentres were −2.5…+2.6 s at 320–1040 km,
against the regional model up to −4.3 s (mostly a constant shift that the origin time
takes). The outer grid is searched after the box, over the picks the box's events left.
The GDMS network (685 stations) gives 65,600 outer nodes beside 41,000 in the box.

**Judge.** An outer candidate is located the way the desk locates an earthquake beyond
its stations (`locate_beyond`: the chosen model where its validity holds, other
regions' models, AK135; the regional model within 1000 km, AK135 beyond; the depth held
at 33 km when the nearest station is over 100 km away; a grid-search start the first
time, the two rescans refine from the solution). Its picks are chosen and scored in the
kept model with stations out to 2500 km, over the outer grid's prior (its area, 300 km
of depth). It is an event only when, besides τ and the floors, `OuterJudge` holds:

| gate | value | data |
|---|---|---|
| P sites in the event | ≥ 6 | every replay event with ≥ 6 P picked was declared; 5 P gained nothing (below) |
| residual RMS | ≤ 2.0 s | the catalogue hypocentres fit the events' P with 0.55–1.52 s; declared events 0.21–1.26 s |
| apparent velocity (plane fit of the first P against the model's at the same stations) | ratio within 1/1.25…1.25 | accepted real events 0.88–1.10; noise and plane waves 0.41, 0.52, 2.2, 35 |
| likelihood | τ + 3 = 10 | declared real events LLR 13.0–31.3 |
| epicentre | outside the box, within 1100 km of a station | candidates the locator moves back into the box are the box's |

When the box accepts a candidate, the outer grid's candidate from the same seed is
judged as well, and takes its place when it holds at least half of its picks and its
posterior odds are higher: `LLR_far − LLR_box + ln(V_far / V_box)`. Each LLR's Occam
factor divides by its own prior volume; with earthquakes as likely per unit volume
outside the box as in it, the prior odds are the ratio of the volumes and cancel that.
Without it the Ryukyu M5.1 (us7000tipl) stayed a ghost on the desk (LLR 31.9 against
the right solution's 31.3). An outer pick set already judged is not judged again until
an event is accepted. Edge widening on the desk (`associate_widening`) ignores outer
events. The teleseismic sentinel keeps an event within 600 km of a detection
(`TeleConfig::same_source_km`): it is that earthquake, located from the same P.

**Replay**, the 12 out-of-network windows (USGS, M ≥ 4.5, 320–720 km from the nearest
picked station; Taiwan network, Hokkaido on the Japanese one). "P" counts the P picked
within 10 s of AK135; an event is the earthquake's when at least half (and 3) of its P
are; error is the epicentre's from USGS, dt the origin time's.

| event | M | nearest | P live / desk | before, live | before, desk | after, live | after, desk |
|---|---|---|---|---|---|---|---|
| us6000u4m9 Luzon Strait | 4.7 | 338 km | 7 / 7 | ghost 281 km, +35 s | ghost 281 km, +35 s | 585 km, −69 s | 593 km, −69 s |
| us7000tuv5 | 4.9 | 456 | 1 / 1 | – | – | – | – |
| us7000tuqy | 4.6 | 339 | 5 / 5 | – | ghost 319 km | – | ghost 319 km |
| us6000u1zc | 5.0 | 389 | 7 / 6 | ghost 237 km, +26 s | 141 km, +14 s | **41 km**, +0.3 s | 141 km, +14 s |
| us7000tth4 | 4.7 | 568 | 2 / 2 | – | – | – | – |
| us6000tyf0 Luzon | 4.7 | 606 | 7 / 7 | ghost 462 km, +55 s | ghost 419 km, +50 s | **13 km**, +2.6 s | 472 km, −53 s |
| us7000tipl Ryukyu | 5.1 | 347 | 10 / 10 | ghost 676 km, +79 s | ghost 458 km, +50 s | **28 km**, +0.2 s | **39 km**, +1.1 s |
| us7000tj4y | 5.0 | 420 | 3 / 5 | – | – | – | – |
| us6000ufzl | 4.6 | 323 | 3 / 3 | – | – | – | – |
| us7000th1q | 5.1 | 715 | 4 / 5 | – | ghost 657 km | – | ghost 657 km |
| us7000tz1n | 5.3 | 644 | 3 / 3 | – | – | – | – |
| us7000u727 Hokkaido | 7.1 | 401 | 11 / 12 | – | – | **83 km**, −7.9 s | **77 km**, −7.1 s |

Every window with at least 6 P picked now makes one event (5/5 live, 5/5 desk); the
rest are PhaseNet's recall at that range, and the two 5-P desk ghosts are the box's as
before. Hokkaido: one event live (7 P 1 S, 43.76N 148.58E, AK135) and on the desk (8 P
2 S, 43.77N 148.50E). Live locations 13, 28, 41, 83, 585 km off; desk 39, 77, 141, 472,
593 km. P from one side fix the direction and leave the distance loose: on u4m9 the
catalogue hypocentre fits the 7 P no better (RMS 1.19 s) than the solution 590 km
farther out (1.26 s), and on the desk a late S at TW.YHNB drew tyf0 out by 470 km
(live took ISG's S and was 13 km off). Such events are declared with a large GAP
(249–345°) rather than located well.

With 5 P sites (`QN_LIVEPICK_OUTER_MINP=5`) no window gained an event, th1q's desk
ghost became an outer event 803 km off, and the quiet hours did not change: 6 stays.

The 11 in-network events and the 3 quiet hours give, live and desk, the same lines with
the outer search as without it (same events, picks, locations, LLRs; the same 2 quiet
events). CPU (release, `monitor.step` with PhaseNet; two runs each): in-network and
quiet windows 7.0 → 8.2 ms per live cycle and 271 → 293 ms per desk window (within the
runs' spread), out-of-network windows 6.4 → 8.1 ms and 199 → 214 ms. The outer grid's
build (once per station list live, per auto-pick on the desk) and the association
alone on GDMS-sized networks (synthetic, 1.8 noise picks per station-hour, no data
evidence): 60 stations 0.08 s and +12 ms (18 → 30 ms), 150 stations 0.18 s and +2.3 ms (5 → 7 ms),
300 stations 0.34 s and +38 ms (73 → 111 ms), 685 stations 0.76 s and +237 ms (339 →
577 ms); the search itself is +50 ms of that at 685 stations, the rest locating the
outer candidates noise makes.

## Output

Every event carries `detection`: its LLR, the magnitude estimate `M` and the top 5
silent counting stations with their `Pdet` (largest first), in the event files
(`event_json` and the automatic event's QuakeML, `auto_event_xml`; optional)
and on `qn_engine::WsEvent`. Every judged candidate, accepted or rejected with the
reason ("LLR", "floor", "RMS", "outside the grid", "rescan below the floor"), is
logged at debug with its time, place, LLR and Occam part, `M`, stations, phases,
RMS and top silent stations (`Judgement::summary`; targets `qn_engine::monitor`
and `qn_engine::auto`), so that a rejection can be explained ("近站未觸發: ISG 0.93,
NACB 0.88").

## Monitor wake-up on STA/LTA

A multi-station STA/LTA coincidence on the live packets makes the next cycle due
early, but not before the data reach the time the monitor's PhaseNet commits the
trigger's picks (`floor(t/D)·D + 30 s + 3 s`, 18–33 s after the trigger): engine
time at the packet plus how far that lies past the packet's end. A cycle any
earlier could not see the picks. The 5 s minimum interval still applies.
