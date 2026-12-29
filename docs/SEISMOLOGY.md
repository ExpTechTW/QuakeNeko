# Seismology

What QuakeNeko computes from the waveforms and how, for a seismologist who wants to judge a result
and for a developer who must change one. The names in `code` are where a value lives; paths without
a directory are under `crates/`. How picks become an event in automatic work is described in
[ASSOCIATION.md](ASSOCIATION.md).

"The desk" is a review window, "the monitor" the unattended automatic detection.

- [Picking](#picking)
- [Location](#location)
- [Magnitudes](#magnitudes)
- [Moment tensors](#moment-tensors)
- [Intensity](#intensity)
- [Response removal](#response-removal)
- [Tsunami simulation](#tsunami-simulation)
- [Limits](#limits)

## Picking

Policy: **pick generously, reject later.** A clear arrival must be picked. The noise picks that a low
threshold lets through are for the association likelihood and the waveform QC to reject, not for a
strict threshold. The measurements behind this are in
[ASSOCIATION.md](ASSOCIATION.md#picks-feeding-the-associator).

### PhaseNet

Local and regional arrivals are picked by PhaseNet with the SeisBench weights "ethz"
(`assets/models/phasenet_ethz_100hz.onnx`). Settings: `PhaseNetConfig` in `qn-picker/src/phasenet.rs`.

| Step | Value |
|---|---|
| Input | raw counts, 3001 samples × 3 components (Z, N, E) at 100 Hz; the model file removes the mean and divides by the peak |
| Before the model | split at gaps (gaps are never filled), mean and line removed, resampled to 100 Hz, causal 4-pole high-pass at 1 Hz |
| Windows | overlap 1500 samples, 250 samples blinded at each edge, predictions averaged per sample |
| Threshold | P 0.25, S 0.2; a trigger ends at half the threshold; the pick is the peak |
| SNR gate | at least 2 |
| S beside P | of an S and a P within 1 s at one station, the more probable stays |
| Weight | HYPO71 weight 0, 1, 2 from probability 0.9, 0.75, 0.5; below that 3 |
| Uncertainty | half the width of the probability peak at half its height |

The 1 Hz high-pass is not SeisBench's: without it Taiwan's microseism sets each window's peak and
small events are flattened.

**SNR** (`qn-picker/src/snr.rs`): the RMS of 1–8 Hz over the 3 s after the pick, divided by the RMS from
10 s to 0.5 s before it. P is read on Z, S on the vector sum of both horizontals. A pick whose SNR cannot be
measured is dropped.

**Fewer than three components.** With one horizontal, it stands in for both. With none, Z is copied to N
and E and only P is picked (`vertical_only_s` is false).

**Live picking** (`qn-picker/src/stream.rs`) runs the same model on a fixed time grid, so its picks do not
depend on how often it runs.

### Guided onsets beyond 1000 km

PhaseNet was trained on local events and misses most teleseismic P: on the 2026-12-18 M 7.1 east of
Hokkaido it picked 5 of 25 GSN stations at 26°–89°. Stations at least `MIN_DISTANCE_KM` (1000 km) from
the epicentre are therefore read by `qn-picker/src/guided.rs`. It is not a detector: it needs an event
with an origin.

1. AK135 predicts P. The common shift of all stations (the median offset of at least 3 onsets, searched
   within ±45 s) corrects for the errors of the origin.
2. On the vertical at 0.5–2 Hz, the first time within ±20 s at which the 1 s RMS reaches 3 times the
   noise is the trigger; the minimum of the AIC (Maeda 1985) round it is the onset.
3. The onset is kept with an SNR of at least 4 and within 10 s of the prediction.

On those records every station had an SNR of at least 5.1, and noise alone at most 0.9. Weights are 1, 2 and
3 (from SNR 20, from 8, below), never 0. No polarity is read.

These picks join the event as automatic picks and the event is located again. Stations still without a P
are then tried once more from the new origin (`qn-engine/src/service/far_picks.rs`).

### Polarity

`qn-picker/src/polarity.rs` reads the first lobe between 0.1 s before and 0.4 s after a P pick, high-passed
at 1, 2 and 4 Hz. It must reach 4 times the noise's standard deviation; from 10 times the onset is
impulsive, below that emergent. If two bands disagree there is no polarity.

### Waveform QC

`qn-pipeline/src/qc.rs` finds dead, clipped (more than 25 % of the record at the rail) and drifting channels.

| Finding | Picking | Magnitudes |
|---|---|---|
| dead, clipped | left out | left out |
| baseline drift | kept: near shaking on a short record looks like drift | left out |
| long-period waves of a distant earthquake | kept | kept: not a fault |

## Location

### Inversion

`qn-locate` is an iterative linearised least-squares inversion (Geiger's method) with HYPO71's weights
(Lee & Lahr), ported from HypoGo. Settings: `LocateConfig`.

- **Weights.** The pick's weight (code 0–4 gives 1, 0.75, 0.5, 0.25, 0), S times 0.5, a distance weight
  that is full to 50 km and zero from 150 km, and from the third iteration a Cauchy weight on the
  residual. The two distances move outwards so that the 6 nearest arrivals keep full weight.
- **Outliers.** Arrivals beyond 4 robust standard deviations, and beyond at least 1.0 s (P) or 1.5 s (S),
  are removed, in up to 4 rounds and never below four arrivals.
- **Starts.** The given start and a point beside the first station, each at 10 km (or the start's depth)
  and at 5, 10, 20, 40, 80 and 150 km. The solution with the lowest truncated misfit wins.
- **Minimum.** Four arrivals at three stations.

Two picks of one phase within 0.05 s at stations that share a site count as one equation
(`DUPLICATE_EQUATION_S`).

### Travel-time models

[assets/traveltime/README.md](../assets/traveltime/README.md) lists every model with its region, source and
licence.

- **Default**: Taiwan H14 1-D.
- **3-D**: TW-PS-H14. Its travel times are computed per station by fast marching, in the background, and
  kept. A station whose table is not ready uses the 1-D model, so one solution can mix both.
- **Station terms**: static P and S corrections for the Taiwan models, added to the travel time. On by
  default in the app.

**The monitor** uses the 3-D tables once any are built, else the default. It uses other models only for
[earthquakes outside the network](ASSOCIATION.md#out-of-network-earthquakes).

**The desk** (`locate_desk` in `qn-pipeline/src/locate.rs`) locates in several models at once when a location is
asked for, by `重新定位` or by itself after an edit. An event that 自動挑選 has just made keeps the location of
the [association](ASSOCIATION.md#desk-auto-pick) until then.

1. the chosen model, unless the event lies outside it: more than half of the picked stations outside its
   box, or the source beyond its reach;
2. up to 2 models of other regions whose box holds the stations, smallest box first, 3-D models left out;
3. AK135.

They are compared by `pick_misfit`: the RMS residual over all weighted picks, each residual counted as 3 s
at most. Another region's model replaces the chosen one only when its misfit is below 0.9 times the chosen
one's, and AK135 replaces the regional result only below 0.9 times that (`OTHER_REGION_MISFIT_RATIO`,
`GLOBAL_MISFIT_RATIO`). A near tie must not flip the model from one location to the next. The origin's
`velocity_model` names the model that was kept.

With picks at 1000 km or more the distance weight is off, and a regional model times the stations within
1000 km while AK135 times the rest.

### Depth

In the chosen model on the desk, and for events inside the network in the monitor, the depth is free.
`depth_source` of the origin says what decided it:

| `DepthSource` | Meaning |
|---|---|
| `Free` | solved with the epicentre |
| `SeismicityPrior` | held at the default-depth grid's value |
| `Conventional` | held at 33 km, where the grid has no value |
| `DepthPhases` | measured from pP and sP |
| `User` | held by the caller (`LocateConfig::fixed_depth`) |

**When it is held.** For AK135, for another region's model and for an event outside the network, the
depth is held when the nearest used station is more than 100 km from the epicentre
(`REGIONAL_DEPTH_CONTROL_KM`). From there a shallower source trades almost one for one against an earlier
origin time. The event is first located at 33 km, then at the depth the grid gives for that epicentre.

**The default-depth grid** is the median depth of past earthquakes in cells of 0.5°. It says what is usual
there, not what this earthquake did. See [assets/depth/README.md](../assets/depth/README.md).

**Depth phases** (`qn-pipeline/src/depth_phase.rs`). When the depth is held and distant stations have P
picks, the desk stacks pP and sP of the stations at 25°–95°, for depths from 0 to 700 km. A result needs at
least 15 stations and passes several gates on the stack. On 15 real events it gave 4 depths, each within
15 km of USGS's or GCMT's but all deeper than the catalogues, by 4–19 km. It resolved none of the 6 deeper
sources under the sea and none of the 5 sources shallower than 30 km. The error shown combines the stack's spread with a
systematic 10 km.

### Errors and quality

- **RMS**: weighted, of the used arrivals.
- **ERH, ERZ**: standard errors from the covariance, with a reading error of at least 0.1 s. With exactly
  four arrivals they are undetermined. They contain nothing of the model's error.
- **Quality**: HYPO71's classes (Lee & Lahr 1975; `qn-locate/src/quality.rs`). The result is the mean of
  both columns, rounded to the worse.

| Class | Fit: RMS, ERH, ERZ | Geometry (at least 6 phases): gap, nearest station |
|---|---|---|
| A | < 0.15 s, ≤ 1 km, ≤ 2 km | ≤ 90°, ≤ the depth or 5 km |
| B | < 0.30 s, ≤ 2.5 km, ≤ 5 km | ≤ 135°, ≤ twice the depth or 10 km |
| C | < 0.50 s, ≤ 5 km, any | ≤ 180°, ≤ 50 km |
| D | otherwise | otherwise |

An origin is marked unreliable (`origin_unreliable`) with an RMS above 3 s, or with quality D and an
undetermined ERH or ERZ. Automatic picking on the desk drops such solutions.

Parity with HypoGo: [qn-locate fixtures](../crates/qn-locate/tests/fixtures/README.md). With gdms-eq, picks
to magnitude: [qn-pipeline fixtures](../crates/qn-pipeline/tests/fixtures/README.md).

## Magnitudes

`qn_magnitude::compute_report` measures every type for each event with the default settings
(`MagnitudeConfig::default`; there is no user setting). On the desk they are measured again whenever the
origin, the picks, the responses or the data change.

ML, ML\*, Mw, Mpd, Md and Mj read the stations whose arrivals located the event. The teleseismic types
read every station with a vertical seismometer record, picked or not; accelerometers are left out. The windows of
ML, ML\*, Mw, Mpd and Mj end 1 s before the next located earthquake arrives, when its origin is within two minutes of this
one; Md and the teleseismic types do not know of it.
Raw samples of 8 000 000 counts or more mark a record as clipped, and it is not used (Md does not check).

Distances are epicentral, except where "hyp." says hypocentral. In the formulas *R* is the hypocentral distance in
km; Δ is the epicentral distance, in km for Mj and in degrees for Ms. For mb and Ms_20, *A* is the ground displacement in
nm and *T* its period in s; for mB_BB and Ms_BB, *Vmax* is the ground velocity in nm/s. `log10 A0` of ML and ML\* is a
function of the hypocentral distance; the epicentral one only sets the 300 km limit and the branch of the curve.

| Type | Formula and source | Measured on | Range | Not measured, or flagged |
|---|---|---|---|---|
| ML | `log10 A − log A0`, Shin (1993, TAO 4:155–170) | Wood-Anderson (2800×) peak of N and E, vector sum, mm | ≤ 300 km; other terms below 35 km depth | SNR < 3, fewer than 2 stations. Lower bound from 6.5. Out of region outside 21–26.5° N, 118.5–124.5° E |
| ML\* | the same readings, Guan, Kuo-Chen & Sun (2020, TAO 31:479) | as ML | as ML | as ML |
| Mw | Brune ω² fit to S displacement spectra, one corner frequency for all stations; `⅔ (log10 M0 − 9.1)`; raised by 0.278 per unit above 4.9 | N and E, from 0.2 Hz, window at most 20 s | ≤ 150 km hyp. | fewer than 2 stations. Lower bound: see below |
| Mw\* | regional moment tensor | HH or BH, 3 components | 50–254 km | see [Regional CMT](#regional-cmt). Out of region where ML is |
| Mpd | `1.088 log10 Pd + 1.673 log10 R + 5.003` (Pd in cm); after Wu & Kanamori (2005), coefficients fitted by gdms-eq to CWA's ML | vertical, first 3 s of P, 0.5 Hz high-pass | ≤ 150 km hyp. | no P pick. Lower bound from 6.0 |
| Md | `1.86 log10 τ − 0.85` (Swarm's coefficients) | vertical, counts; τ until the envelope falls to 2 × the noise | ≤ 300 km | withheld above 4.5, or when at least as many codas outlast their records as were measured |
| Mj | `log10 A + 1.73 log10 Δ − 0.83` (A in μm), Tsuboi (1954) | N and E on a 5 s, h 0.55 displacement seismograph; not EH or SH | ≤ 2000 km | peak within 5 s of the record's end; record ends less than 5 s after the S; record starts late and its peak is in the first 7 s. Lower bound from 8.0. Flagged outside 24–50° N, 123–155° E or deeper than 60 km |
| mb | `log10(A/T) + Q − 3.0`, IASPEI (2013), Q of Gutenberg & Richter (1956) | vertical, WWSSN short-period, T < 3 s | 20°–100°, ≤ 700 km deep | Lower bound from 6.0 |
| mB_BB | `log10(Vmax/2π) + Q − 3.0`, IASPEI (2013) | vertical velocity, 0.2–30 s | 20°–100°, ≤ 700 km deep | EH or SH without poles and zeros. Lower bound from 8.0 |
| Ms_20 | `log10(A/T) + 1.66 log10 Δ + 0.3`, IASPEI (2013) | vertical, WWSSN long-period, 18–22 s | 20°–160°, ≤ 60 km deep | Lower bound from 8.0 |
| Ms_BB | `log10(Vmax/2π) + 1.66 log10 Δ + 0.3`, IASPEI (2013) | vertical velocity, 3–60 s | 2°–160°, ≤ 60 km deep | Lower bound from 8.0 |
| Mwp | peak of the integrated P displacement, Tsuboi et al. (1995), as Early-est measures it; distance correction of Bernardi et al. (2015) | broadband vertical, 0.005 Hz high-pass, at most 120 s | 5°–105° | SNR < 3, fewer than 4 stations. Lower bound from 7.5 |
| Mwpd | area of the P displacement over the rupture's duration, Lomax & Michelini (2009) | as Mwp, sampled at 12.5 Hz or more | 5°–90° | as Mwp, no lower bound |
| Mww | W-phase moment tensor | broadband vertical with poles and zeros | 5°–90° | see [W phase](#w-phase) |

Formulas and constants: `scale.rs` (ML), `mw.rs`, `pd.rs`, `md.rs`, `mj.rs`, `teleseismic.rs`, `mwp.rs`,
`mwpd.rs` and `config.rs` in `qn-magnitude/src`.

**The event's value** is the mean of the stations within 0.5 of the median for ML, the median of the
stations within 0.5 of the median for Mpd, the mean for Md, and the median for the others.

**When Mw is a lower bound** (`MwResult::bound_reason`): the spectral value is 6.0 or more; the corner is at
most twice the lowest frequency fitted; the corner implies a stress drop above 100 MPa; or most bands
start at 0.2 Hz and an event of this size would have its corner within twice that.

**The teleseismic types need a visible P.** mb, mB_BB, Mwp and Mwpd read a station only where the 1–5 Hz RMS
of the 25 s after P is at least 3 times that of the 10 s before it. The noise window is as long as the
signal window. Without both rules an Md 2 earthquake read Mwp 7.0 from noise.

**Checks against other sources.**

- Mwp against GCMT: median misfit 0.04 for Mw 6.0–7.5 (10 events), 0.27–0.49 too low above.
- Mwpd: median misfit 0.08 (14 events), still 0.16–0.29 too low for long shallow ruptures from 7.5 up.
- mb and Ms_20 formulas: [ISC readings](../crates/qn-magnitude/tests/fixtures/isc_parity/README.md). The Q table:
  [qn-magnitude/data](../crates/qn-magnitude/data/README.md).
- ML, Mw and Mpd: [gdms-eq parity](../crates/qn-magnitude/tests/fixtures/README.md).

### Flags

A magnitude can carry these flags (`qualifier.rs`, `warning.rs`):

- **Lower bound**: the method saturates; the interface writes `≥`.
- **Out of region** or **too deep**: outside what the formula was fitted for, or, for Mw\*, outside the
  crust its Green's functions were computed for. The value is still measured. It matters for the preferred
  magnitude in one case: an Mj out of its region does not take the place of a lower bound.
- **Possibly inaccurate**, for one of these reasons:
  - the S window is shorter than the source at more than 25 % of the Mw stations;
  - a moment magnitude differs by 0.3 or more from the median of at least 2 others, or lies 0.2 or
    more below another type's lower bound;
  - from magnitude 6.0, more than 10 % of the stations are within one rupture length (ML, ML\*, Mj, Md);
  - the stations' standard deviation exceeds 0.35 with at least 3 stations;
  - fewer than 3 stations.

### Preferred magnitude

`qn_core::headline_magnitude` picks the magnitude an event is known by, the first of:

1. ML, then ML\*
2. Mw, then Mw\*
3. Mww, from 5 stations and 6.0 up
4. Mwp, from 4 stations and 6.5 up; Mwpd instead when both reach 7.2
5. Md, Mpd, Mj
6. the IASPEI types: when mB_BB or Ms_BB reaches 6.0, Ms_BB first for a source down to 60 km and
   mB_BB first for a deeper one; otherwise mb, mB_BB, Ms_BB, Ms_20

A value from steps 1, 2, 5 or 6 that is a lower bound or possibly inaccurate gives way to the first sound one
of Mww (step 3), Mwp or Mwpd (step 4), Mj and the IASPEI types. This is why a large earthquake in Taiwan is not
headed by its saturated ML.

## Moment tensors

Both inversions solve a deviatoric tensor (no volume change) at a point source and report the scalar
moment, the double-couple share and both nodal planes.

### Regional CMT

`qn-magnitude/src/cmt.rs`, ported from gdms-eq, with the settings of NIED's AQUA. It gives Mw\*. The desk
tries it for every event, the monitor from a largest magnitude of 3.0.

| Setting | Value |
|---|---|
| Stations | HH or BH with a response, 50–254 km away, at least 3; a component needs SNR 3 |
| Band | 0.02–0.05 Hz; from magnitude 5.0, 0.01–0.05 Hz |
| Second band | 0.05–0.10 Hz, when fewer than 8 stations pass in the first and more pass in this one |
| Window | from the origin time: 60 s; 90 s from magnitude 4.0; 120 s from 5.0 |
| Centroid search | depth ± 12 km, ± 10 km north and east in 5 km steps, −3 to +6 s |
| Rejected stations | amplitude off the distance trend by a factor of 3; mean correlation below 0.4; the worst quarter once |
| Quality | variance reduction ≥ 0.8 A, ≥ 0.65 B, ≥ 0.5 C, else D; D below 5 stations; one class lower with a gap above 270° |

The magnitude that selects the band is the first there is of Mw, ML and Mpd. A result that differs from it
by 1.0 or more is rejected (`MAX_MW_STAR_OFF`): it is noise or a distant earthquake. A quality D solution is
still shown.

**Green's functions**: `assets/gf/gf_taiwan_reg.bin.zst`, computed for a Taiwan crust, for depths of 2–160 km
and distances of 2–257 km. The file is in the compact form `GFS2` (`gf_compact.rs`), which is lossy: every
second sample, in 12 bits. Compared with the plain store below 0.1 Hz:

- relative difference per node: median 5.6e-4, 99 % below 1.9e-3, largest 1.4e-2;
- 400 synthetic inversions with noise: 399 chose the same node, Mw differed by at most 0.0047;
- harder cases (3 stations, or several times the noise): about 1 in 100 takes a node that fits as well, with Mw up to
  0.03 off.

`QN_GF_STORE` names another file, in `GFS1` (plain) or `GFS2` form.

### W phase

`qn-magnitude/src/wphase.rs`, after Kanamori & Rivera (2008), Duputel et al. (2012) and Hayes et al. (2009).
It gives Mww, which does not saturate. Only the desk measures it. The module's header compares each step
with those papers.

- **Data**: verticals from P to P + 15 s per degree. A complete result needs the records up to 28–35 minutes
  after the origin. For a fresh event the stations within 50° (about 22 minutes) give a first value, and it is
  measured once more when the other records exist.
- **Band**: 1–5 mHz from magnitude 8.0, up to 6.7–20 mHz below 6.5 (`W_PASSBANDS`).
- **Green's functions**: PREM, fetched from the IRIS Syngine service and kept in the app's data folder. Offline
  and without kept ones there is no Mww. They are nearly all of the time that Mww takes. Syngine works out one
  request after the other, however many are open, so little is asked of it: one moment tensor recorded at three
  azimuths at the distance of each station, 16 stations in a request, from which the Green's functions follow
  (`wphase/greens.rs`); they are Syngine's own to 2·10⁻⁷. The depths of the centroid search are inverted while
  the next ones are on their way.
- **Accepted** with at least 5 stations and a misfit of at most 0.8.
- **Centroid depth** is searched round the hypocentre's, never above 12 km. It is shown with the tensor and
  does not change the location.
- **Quality** A with at least 30 channels and a gap of at most 270°, else B.

Against GCMT for 15 earthquakes (`qn-engine/tests/wphase_parity.rs`): median difference 0.03 for the 12 from
Mw 6.5 up; the median rotation between the mechanisms is 13°.

## Intensity

`qn-dsp/src/intensity.rs` computes every scale from acceleration in gal (cm/s²) with the response removed. The
intensity map and the channel analysis window use the same code. The map reads up to 30 minutes and
prefers accelerometers, then low-gain, then high-gain seismometers.

| Scale (label in the interface) | Reads | Components | Class |
|---|---|---|---|
| Taiwan CWA 2020 | PGA after a 10 Hz low-pass; PGV after a 0.075 Hz high-pass | vector sum of all three | below 80 gal from PGA; from 80 gal up from PGV, at least 4 |
| CWA pre-2020 (in force until 2019-12-31) | unfiltered PGA | largest single axis, vertical included | 0–7 from PGA alone, no 5- / 5+ or 6- / 6+ |
| Japan JMA | acceleration through JMA's frequency filter, the level exceeded for 0.3 s in total | vector sum of all three | `2 log10 a + 0.94` |
| Japan LPGM | absolute velocity response, 5 % damping, 1.6–7.8 s | vector sum of the horizontals | 0–4 at 5, 15, 50, 100 cm/s |
| USGS MMI | unfiltered PGA and high-passed PGV, Worden et al. (2012) | the larger horizontal, no vertical | below MMI 4.5 by PGA, PGV above 5.5, their mean between |
| China CSIS (GB/T 17742-2020) | PGA and PGV after a 0.1–10 Hz band-pass | vector sum of all three | mean of both; PGV alone when both reach 6; needs more than 20 Hz sampling |

The bounds are the constants `CWA_PGA_BOUNDS`, `CWA_PGV_BOUNDS`, `CWA_OLD_PGA_BOUNDS` and `JMA_LOWER_BOUNDS`.

The two CWA scales can differ by a class at the same station even below 80 gal: the vector sum is larger than
any one axis, and the low-pass lowers it. CWA does not state the single-axis rule; it was read off the
bureau's own maps of one earthquake in both scales (`cwa_old_pga`).

MMI reads what ShakeMap reads: "the larger of the two horizontal components, rather than as either a vector sum,
or as a mean value" (Wald et al. 2005, ShakeMap manual, USGS Techniques and Methods 12-A1). How the PGA and the PGV
value are joined is this program's own rule. JMA, CWA 2020 and CSIS include the vertical in their vector sum.

A missing component counts as zero, so the result is then too low; without any horizontal there is no MMI. The
reading says whether all three were there.

## Response removal

**Where a response comes from.** There are two sources: the station metadata (FDSN StationXML) and the response
store (files the user added, for this session or saved). Only an epoch that covers the time of the data is used
(`Station::channel`): another epoch may be another instrument's. When none covers it the channel counts as one
without a response, and the channel details and the analysis window list the epochs that are known.

- Magnitudes and the association read the station metadata; the store fills in a channel that has no poles
  and zeros there, and one whose metadata does not cover the time (`enrich_stations_from_response_db`).
- Intensity, spectra and the channel analysis read the store first. The closest channel match wins, and between
  equal matches one kept for the session comes before a saved one. When the channel itself has none, the store also
  accepts another location code and N and E for 1 and 2. Intensity and the channel analysis fall back to the metadata's poles and zeros.

**Two ways it is used:**

| Used for | How |
|---|---|
| ML, Mw, Mpd, Mj, the association | counts divided by the total sensitivity; the bands lie inside the flat part of the sensors used |
| mb, mB_BB, Ms, Mwp, Mwpd, Mw\* | poles and zeros in the frequency domain, else the sensitivity |
| Mww | poles and zeros only |
| Intensity, channel analysis | all stages of the response, in the frequency domain, 60 dB water level, cosine band 0.01–0.02 to 40–45 Hz (lowered for slow channels); records of at least 4 s |

Data that are already calibrated are only scaled: a file whose header says acceleration without poles and
zeros, and GDMS files at 10 000 counts per gal, the latter only when the user chooses so in the analysis window.

**Without a response** nothing is guessed:

- picking, polarity, location and Md work as usual, because they read counts;
- no other magnitude is measured at that station (reason `no_response`);
- no intensity is shown for it;
- in the association the station counts with its arrival times only.

Response evaluation against ObsPy: [qn-dsp fixtures](../crates/qn-dsp/tests/fixtures/README.md).

## Tsunami simulation

`qn-tsunami` moves the sea floor by an earthquake and follows the wave over the real sea. It runs only when
the user starts it ([DESIGN.md](DESIGN.md#tsunami-window)); it is a simulation and never a warning.

### The earthquake

A place and a moment magnitude are enough. Everything else can be given, and what is left blank is settled by
`resolve` in the order below. The form shows it before the run; the result and the picture list **every** value
with where it came from (`Provenance`): filled in, from the event, derived, usual value, assumed, or not used.

| Value | When it is blank |
|---|---|
| Depth, strike, dip, rake | from the plate interface (Slab2) when the earthquake can lie on it; else assumed, with a caution |
| Which nodal plane | the one closer to the plate interface; for another reverse fault the one that dips less; else the first of the two. When neither lies within 35° of the interface a caution says to try the other |
| Kind | interface, intraslab or crustal, from the depth, the magnitude and the angle to the plate interface |
| Length and width | a relation for that kind: Strasser et al. (2010) for the interface and the slab, Yen & Ma (2011) in the crust of Taiwan from Mw 7.27 (its relation for smaller ones does not meet it), Blaser et al. (2010) for other reverse faults, Wells & Coppersmith (1994) for the rest. Nine relations can be chosen |
| Slip | from the seismic moment, the size and the rigidity: 40 GPa on the interface, 60 in the slab, 30 in the crust |

Two of these choices are steps: a few kilometres seaward of the trench, or a few kilometres deeper, another kind of
fault is taken, and the energy of the wave can differ by a factor of eight. The cautions name the choice.

The sea floor moves as Okada (1985) gives it for one rectangle or for a table of them. Okada's ground ends at the sea
floor, but a hypocentre and the plate interface are given below the level of the sea: the depth of the water at the
epicentre is taken off first. The depths of a table are taken as they are. Two effects can be turned off:
horizontal motion of a slope lifts water too (Tanioka & Satake, 1996), and deep water smooths what is narrower
than it is deep (Kajiura, 1963). A table can give every patch its time and how long it rises; more than 16 different
times are put together in groups, and the result says so.

### The sea

Depths are GEBCO 2026 ([data/tsunami/README.md](../data/tsunami/README.md)). An outer grid holds the ocean and up
to a few finer ones the nearest coast, or a coast that the user names. How fine they are follows from the level
of detail and the area: about 4′ for *fast*, 2′ with 30″ at the coast for *standard*, 1′ with 15″ for *fine*.

At the end of the area a wave leaves (radiation); 2 to 10 % of its height comes back, the most when it arrives at an
angle, and up to 20 % close to a corner. A strip that calms the water can be chosen instead: 20 cells in the leap-frog
models, 30 in the others. The strip lies inside the area, and heights in it are too low. Basins of less than 2000 km²
without a way to the sea are taken as land, and all water is at least 1 m deep. The list of parameters has these
limits too.

### Eight models

All eight solve the shallow-water equations on the sphere with the Earth's rotation. They are **written here from
the published equations**. They are not the programs of the institutes and do not speak for them, and no code of those
is in here. Each was compared with its original (below). The head of each file says what it follows, what it adds and
where it differs.

| Model | From | What sets it apart |
|---|---|---|
| TUNAMI-N2 | Japan, Tohoku University | non-linear, friction, run-up; staggered leap-frog grid |
| TUNAMI-F1 | Japan, Tohoku University | linear: for the open ocean, the fastest |
| JAGURS | Japan and Australia | TUNAMI-N2 with dispersion (Boussinesq terms): short waves fall behind |
| COMCOT | USA (Cornell) and New Zealand | linear outside, non-linear in the finer grids |
| MOST | USA, NOAA | split along the characteristics; the volume is not kept exactly, by up to 0.6 % of the lifted water in 6 h over a real sea floor |
| GeoClaw | USA, University of Washington | finite volumes with f-waves; holds bores; here without its adaptive grids |
| Tsunami-HySEA | Spain, Málaga | two stages: staggered in water deeper than 20 m, where it damps little; finite volumes near the shore |
| easyWave | Germany, GFZ | the equations of TUNAMI-F1, with the same results here |

The recommended model follows the use of a region, not a better result there: TUNAMI-N2 for Japan and wherever
nothing else is usual, COMCOT for Taiwan and New Zealand, GeoClaw for the west coast of North America, MOST for
Alaska and the Pacific islands, Tsunami-HySEA for the Mediterranean, the north-east Atlantic and the Caribbean,
easyWave for the Indian Ocean.

The step in time keeps the Courant number at 0.8, where 1 is the limit of the schemes. Tsunami-HySEA counts the sum
over both directions and takes 0.5, as the example that comes with the program does; its limit is 0.8. It needs two to
three times as many steps as the others.

A grid may go round the Earth: its first and last column are neighbours. A finer grid cannot lie across that seam.
Where the published scheme fails on a real sea floor, something was added to it, and the head of the file says what:
MOST takes another mean of the wave speeds over a step of the bed, without which one shoal drained a closed sea by 41 %
in 6 h.

### Compared with the original programs

In December 2026 every model was run beside its original on the same depths, the same lifted water and the same step:
a sea off Japan (2′ cells, four hours, the 2011 earthquake, 14 gauges) and a shore (3″ cells, half an hour, flooding,
9 gauges). The numbers are the rms difference over the whole record of a gauge, in percent of its highest wave: that
of the worst gauge and of the median one.

| Model | Original | Sea | Shore |
|---|---|---|---|
| TUNAMI-N2 | listing in its manual, v3.1; the rule for dry cells is not printed there and was written after the text | 2.6, 1.1 | 3.1, 1.4 |
| TUNAMI-F1 | scheme in the manual of TUNAMI-FF; the program of the institute is not public | 1.6, 1.0 | – |
| COMCOT | v1.7 | 1.6, 1.0 | 2.8, 1.4 |
| JAGURS | V0704, with dispersion | 5.0, 2.6 | 6.2, 4.3 |
| MOST | v2.5 of NOAA | 12, 6.1; in the deep sea 0.8 to 2.1 | 12, 5.2 |
| GeoClaw | of December 2026, on one grid | 3.1, 2.0 | 3.3, 2.1 |
| Tsunami-HySEA | v1.3.0, both without the rotation of the Earth | 0.2, 0.0 | 0.0, 0.0 |
| easyWave | of December 2026 | 9.2, 4.1 | 3.8, 0.9 |

What is left has a cause that is known: with the departures that the heads of the files name undone, the two agree to
the last digits of the computer (the leap-frog models), within 0.03 % (GeoClaw), and within 0.05 % in the deep sea and
1.1 % at a coast (MOST). The largest are:

- **The first step.** Our fluxes start half a step ahead of the surface. The waves of TUNAMI and COMCOT come half a step
  late, those of JAGURS and easyWave half a step early.
- **The open edge.** Each program lets a wave out in its own way; JAGURS and easyWave have the most of their
  difference from it, and from g = 9.8 m/s² and a radius of the Earth of 6384 km.
- **The water's edge.** The depth of a face beside a dry cell, and that no cell gives away more water than it has.
  COMCOT makes 0.3 % of water on the shore, JAGURS 0.13 %, ours none.
- **MOST** has friction inside its sweeps, takes one slope over two cells where ours takes both, and takes water of
  less than 5 m for land.
- **Shallow water in the linear models.** All of them deepen it to 10 m here, as easyWave does. COMCOT does not: 6 % rms
  in the highest water of its outer grid nearer to the coast than 200 m of depth. The limit is a parameter.

COMCOT was compared with a finer grid inside too: 0.6 % rms in the highest water of the deep sea, 1 % in the finer grid,
5 % on its flooded land. The nested grids of the other programs were not compared. Small seas with numbers of the
originals are tests (`original.rs` in both folders of `solver/`).

### At the coast

**Height.** The height at a coast is the highest surface in the coastal cell above the ground **as the earthquake left
it**: where the coast sank by 0.5 m, a wave that reaches 1 m above the old level of the sea is 1.5 m high. Gauges are
read in the same way, because a tide gauge goes down with its ground. The linear models end at a wall and take water of
less than 10 m for 10 m deep: Green's law takes the height from the depth of the cell (at most 50 m) to 1 m. The others
flood the land: their height is read in water of 10 m or less, and only deeper cells are taken to 10 m. The height of a
zone is the mean and two standard deviations of its coast points without extreme values, as the Japan Meteorological
Agency does it for distant earthquakes.

**Arrival.** The first time the surface differs by 1 cm (can be set) from what the earthquake itself left there, but not
before a long wave can have come: a great earthquake lowers the sea floor by centimetres hundreds of kilometres away,
and the water there runs at once. The earliest time comes from the depths alone (fast marching at √(gh), at least 5 m
deep), from the area where the sea floor moved by 5 % of its greatest motion or more, less a tenth, because the rim of
that area is not sharp.

**Currents.** The highest speed in a cell, from the flux and the depth at its sides. Water of less than 10 cm does not
count, nor in the leap-frog models a moment when the speed is more than twice √(gh): there a cell is just running dry
and the quotient of flux and depth is no current. A cell gets at most the highest speed of the eight around it: in a
bay of one cell the leap-frog models can find 15 m/s under a wave of 0.3 m, and no grid resolves a current so narrow.
Currents need finer cells than heights do and are a rough guide.

**Models differ most here.** For the same earthquake and grid the height of a zone can differ by a factor of three
between two models; in the deep sea it is less than 1.3, and 1.5 close to the source (table below). On a plane
beach with fine cells they are alike: a solitary wave climbs as high as Synolakis (1987) found, within 12 %.

### Compared with records

The 2011 Tohoku earthquake with the 55 patches of slip of Fujii et al. (2011), 4′ cells, four hours, against the
deep-sea buoys of NOAA (`qn-tsunami/tests/tohoku2011.rs`):

| Highest wave, m, and its minute | 21418 | 21401 | 21419 | 21413 |
|---|---|---|---|---|
| recorded | 1.67, 32 | 0.66, 66 | 0.54, 91 | 0.81, 80 |
| TUNAMI-N2 | 1.70, 29 | 0.56, 65 | 0.50, 89 | 0.78, 81 |
| COMCOT | 1.70, 29 | 0.56, 65 | 0.50, 89 | 0.78, 81 |
| JAGURS | 1.33, 30 | 0.49, 66 | 0.43, 89 | 0.67, 79 |
| MOST | 1.45, 29 | 0.51, 64 | 0.46, 87 | 0.68, 82 |
| GeoClaw | 1.35, 29 | 0.52, 64 | 0.47, 88 | 0.67, 81 |
| Tsunami-HySEA | 1.51, 29 | 0.53, 65 | 0.46, 89 | 0.74, 81 |

TUNAMI-F1 and easyWave differ from TUNAMI-N2 by less than 0.01 m there. The whole wave comes 1.5 to 2.5 minutes
early in every model: the fault slips all at once in this source, and the water is taken as incompressible and the
Earth as rigid.

## Limits

- **Stations on one side.** Beyond the network the direction is known and the distance is not. Such an event
  can be hundreds of kilometres off; look at the gap.
- **A held depth is not a measured depth.** Check the depth source before comparing depths.
- **A free depth stops at 300 km** (`LocateConfig::max_depth`). Deeper needs a held depth.
- **ERH and ERZ are too small** where the velocity model is wrong, because they contain only the residuals.
- **ML is for Taiwan, Mj for Japan.** Elsewhere they are flagged and serve as an indication only.
- **Mw\* uses a Taiwan crust everywhere.** Outside Taiwan it is computed all the same, and flagged. Its
  mechanism and depth are then as doubtful as its value.
- **Large earthquakes** (from about 6.5) need Mww, Mwp or Mwpd, and those need distant stations: add the
  global stations on the desk. The monitor does not measure Mww.
- **PhaseNet** picks few arrivals from several hundred kilometres outward, and S more rarely than P.
- **Automatic results are not reviewed.** Small events with 3 or 4 stations are the most likely to be wrong.
- **A tsunami simulation is as good as its earthquake.** One rectangle with even slip can be off by a factor of two
  near the source, and the wrong nodal plane by more. Fill in what is known and look at what was assumed.
- **Tsunamis: no tide, no harbours, no sea walls.** The finest cell is 15″ (some 450 m). Heights are not run-up
  heights, and the flooded land is a hint, not a map. Later waves can be higher than the first, also after the
  simulated time.
- **Short tsunami waves** (narrow faults, some 45 km and less) fall behind the first wave on a long way. Only
  JAGURS computes that; the others give a first wave that is too high far away.
