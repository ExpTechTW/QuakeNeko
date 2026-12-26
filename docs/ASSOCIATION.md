# Automatic association

How picks become events without a person: in the monitor (`qn_pipeline::realtime`) and in the desk's
auto-pick (`qn-engine/src/auto.rs`). Both call `associate_and_judge` in `qn-pipeline/src/workflow.rs`. For
the picker, the locator and the magnitudes themselves see [SEISMOLOGY.md](SEISMOLOGY.md).

A grid search proposes hypocentres that several picks agree with. Each proposal is located and then judged
by a log-likelihood ratio (LLR): is this an earthquake, or did background triggers happen to line up?
Counting matching picks alone cannot tell, because it sees neither the stations that should have picked
and did not, nor that a pick on a noisy station means little.

The judgement follows Horiuchi et al. (2005, BSSA 95(2)), Liu & Yamada (2014, BSSA 104(3)), Tamaribuchi et al.
(2014, Zisin 67(2)) and GaMMA (Zhu et al. 2022, JGR 127). The grid is ported from gdms-eq and must stay
bit-identical to it in gdms-eq's configuration (`tests/assoc_parity.rs`).

- [Steps](#steps)
- [Picks feeding the associator](#picks-feeding-the-associator)
- [Candidate grid](#candidate-grid)
- [Model](#model)
- [Sites](#sites)
- [Pick windows](#pick-windows)
- [Calibration](#calibration)
- [Out-of-network earthquakes](#out-of-network-earthquakes)
- [Distant earthquakes in the monitor](#distant-earthquakes-in-the-monitor)
- [Monitor cycle](#monitor-cycle)
- [Monitor wake-up on STA/LTA](#monitor-wake-up-on-stalta)
- [Desk auto-pick](#desk-auto-pick)
- [Output](#output)
- [Known limits](#known-limits)

## Steps

1. The grid proposes the best remaining candidate.
2. It is located from its grid node.
3. At every station, for P and for S, the free pick with the most evidence inside the
   [pick window](#pick-windows) is chosen, if that evidence is positive. The event is located again. This is
   done twice.
4. The last location is scored. It is an event when all of these hold:
   - LLR ≥ τ = 7;
   - at least 3 sites, 4 phases and 2 P, also after the last choice of picks;
   - RMS ≤ 3 s (`QualityGate::max_rms`);
   - the hypocentre lies inside the grid box and above its deepest node.
5. An accepted event takes its picks, and at each station every free pick between its P window and its S
   window. Those could otherwise seed a second copy of it.

A rejected candidate's seed is not tried again.

## Picks feeding the associator

The likelihood can only weigh the picks it gets, so the picker is generous: P 0.25, S 0.2, SNR at least 2
([details](SEISMOLOGY.md#picking)).

**Why these thresholds.** Public EarthScope records of 11 earthquakes of M 3.7–5.3 near Taiwan and 3 quiet hours
were replayed through the live chain (test `live_replay` in `qn-engine`, ignored by default because it needs the
records). A clear arrival is one with SNR ≥ 5 at the predicted time. The first column also lacked the hole picking
described below.

| Live replay | P 0.5 / S 0.4 | P 0.25 / S 0.2 |
|---|---|---|
| clear P picked | 80 of 94 | 87 of 94 |
| clear S picked | 10 of 46 | 23 of 46 |
| events declared | 11 of 11 | 11 of 11 |
| largest location error | 39.3 km | 27.5 km |
| with 1 % of the records lost and 2 % late: events declared | 7 of 11 | 11 of 11 |
| quiet hours: picks per station-hour, events | 0.95, 0 | 1.82, 2 |

No catalogue was at hand that could confirm the two quiet events (M 2.8 and 2.9, P and S at 4–5 stations). P 0.2
found no further clear P and neither did an SNR of 1.5; both only added noise. S 0.2 found 7 more clear S than 0.25.

The desk's auto-pick gained as well with P 0.25 / S 0.2: 87 instead of 83 of the 94 clear P, 21 instead of 9 of the 46 clear S, and
a largest location error of 18.0 km instead of 36.1 km.

**Why the SNR gate.** In a study of 132 station-hours with thresholds of 0.3, 67 % of the P picks had an SNR below 2,
and no pick of a catalogue event did.

**No second pass.** A sparse network is not picked again at 1.5 Hz with a threshold of 0.2: such a pass was the main
source of false events.

Dead and clipped channels are not picked. Channels with baseline drift are, because near shaking on a short record
looks like drift.

### Live picking on a fixed grid

`qn-picker/src/stream.rs`. The monitor's PhaseNet windows start at multiples of 15.01 s of absolute time, so the
picks do not depend on how often a cycle runs, and none sits at the edge of a cut.

- Each window is prepared from 20 s before it, which lets the high-pass settle.
- A sample is final once the window that starts at or before it is complete and 3 s more have arrived. That is
  18–33 s after the sample.
- After a gap or late data the stream starts again at the new data. The hole this leaves is picked
  as soon as its data are there. Without this, every late packet cost 40–60 s of picks.

### Vertical-only stations

A station with only a vertical is picked for P: Z is copied to N and E, and S is not trusted. The monitor takes each
station's instrument with the most horizontals. If a station gains or loses horizontals, its stream starts again.

In the replay above with the horizontals of half the stations removed, 86 of 94 clear P were picked and 11 of 11
events declared; with all removed, 84 and 11, and the two quiet events were not declared. The locations are a few
kilometres worse without S.

## Candidate grid

`AssocGrid` in `qn-pipeline/src/assoc.rs`. Each pick votes for a node when it fits the node's origin time; its vote is
its probability, reduced by the misfit to half at the edge of the tolerance. The best candidate comes first.

| Setting (`AssocConfig`) | Value |
|---|---|
| Box | 21.0–26.5° N, 118.5–124.5° E, every 0.1° |
| Depths | 3, 8, 13, 18, 25, 35, 50, 70, 100, 140, 190, 250 km |
| Seed | the earliest P, for nodes within 40 s of travel time |
| Tolerance | P 2 s, S 3 s |
| Longest travel time | 120 s |
| Reach of the 1-D table | 900 km (`TABLE_MAX_KM`) |
| Minimum | 2 P, 4 picks, 3 sites, probability 0.2 |

The minimum is set in `AutoLocateConfig::default`: it is the likelihood's own floor and the picker's lower
threshold (`picker_vote_floor`), so the grid never hides a candidate from the likelihood. `AssocConfig::default`
has gdms-eq's higher minima.

## Model

`qn-pipeline/src/likelihood.rs`, settings in `LikelihoodConfig`. The LLR compares "an earthquake at this hypocentre
with magnitude M" with "these picks are background triggers". It is a sum over the stations plus one Occam factor.
Logarithms are natural except where written `log10`.

**Which stations count.** A station counts when its data cover the time from 5 s before to 3 s after the predicted P.
A station whose P has not arrived yet says nothing, nor does one with a gap there. Gaps elsewhere do not matter:
each stretch of data is looked at, not only the longest one. When it was the longest, one missing second after the 2026-12-14
Hualien M 4.2 made every Taiwan station "not yet arrived", and the LLR fell from 56 to −18.2.

Beyond 900 km a station neither counts nor gives a pick. The Taiwan network cannot say anything about it, and a
station that far away can only do harm: for that Hualien earthquake, dead channels in Japan 780 km and more away cost 8.3 in
silent terms.

**What is measured once per run** (`EvidenceSource`):

- *Noise*: per station the median, over 3 s windows, of the peak displacement, processed as for Mpd. Windows near
  picks (−1 to +10 s) are left out. None without a sensitivity, or for a channel that hardly changes.
- *Pd*: the peak displacement in the 3 s after each P pick; at least 1 s, and never past the S.
- *Rate*: the station's own picks of that phase per second, `(count + 1) / span`, at least 1 per 1800 s. It
  makes a pick on a station that triggers all the time weak evidence. The span is the time the monitor has been
  collecting (at most its pool of 600 s), or the desk's window.

**Magnitude M**: the median Mpd of the event's P picks within 150 km. Without one, the amplitude and silence
terms are left out.

### Terms

1. **Time**, for each pick of probability `q` and residual `r`:

   `ℓt = ln( q · f(r) / rate + 1 − q )`, with `f(r) = (1 − ε) · N(r; 0, σ) + ε / (2 · tol)`

   ε = 0.05; σ = 0.3 s + 0.015 × travel time for P, 0.5 s + 0.025 × travel time for S. `tol` is the
   [pick window](#pick-windows); outside it there is no pick.

2. **Amplitude**, for each P with a Pd within 150 km:

   `ℓa = ln N(log10 Pd; log10 Pd_pred, 0.35) − ln N(log10 Pd; log10 noise + 0.3, 0.3)`

   `Pd_pred` is what M gives at that distance. A pick at the level of the noise speaks for noise.

3. **Silence**, for each counting station within 150 km without a P:

   `ℓm = ln(1 − Pdet)`, with `Pdet = 0.98 · Φ( (log10 Pd_pred − log10(3 · noise)) / 0.35 )`

   A quiet station near the source that saw nothing is what rejects a false event. The factor 0.98 (`p_fail` 0.02)
   limits the cost of one silent station to `ln 0.02 ≈ −3.9`, because a broken channel can still send data. A missing
   S is not counted.

4. **Occam factor**, once and never positive:

   `ℓo = ½ · ln det( Σ ⊘ w wᵀ )`

   Σ is the covariance of position, depth and origin time from the picks' travel-time derivatives and σ, plus floors
   of 0.5 km, 0.5 km, 1 km and 0.05 s. `w` holds the side of the grid box (twice), its depth range and the time span,
   each divided by √(2π); a direction that the picks do not constrain has that width and costs nothing. Four
   unknowns can fit four or five times almost always, so a good fit of few picks is no evidence in itself; this
   term takes that gain away.

   Typical values: −7 to −11 for 4–6 phases that line up far outside the network, −12 to −17 for 3–4 stations inside it,
   −19 to −22 for a well recorded event.

   The time span counts as 300 s at most (`occam_span_s`), however long the window is. τ was calibrated on that length.
   The locator's ERH and ERZ are not used here: with four phases they are undetermined, and those are the
   candidates that need the penalty most.

A station without a response gives time terms only.

## Sites

One vault is often listed under two network codes (G.INU and PS.INU, IU.TATO and TW.TATO). Its picks are the same
arrivals and must not count twice. Stations within 1 km and 100 m of elevation are one *site* (`SITE_RADIUS_KM`,
`SITE_ELEV_M` in `stations.rs`). A site gives:

- one pick per phase to the terms: the most probable, then the one with the higher SNR;
- one silence term, if none of its stations picked the P: that of its most sensitive station;
- one vote per phase in the grid, one station in every minimum, one magnitude in M.

The event still takes the picks of all its stations, and the location uses one of two equal equations.

## Pick windows

A pick may belong to an event when it lies within 1.5 s (P) or 2.5 s (S) plus 0.045 × the travel time of its
prediction (`RescanConfig`, `ASSOC_TOL_FRAC`).

The 0.045 is more than gdms-eq's 0.03, which stays the default of `RescanConfig`. A sparse network's first location can be
10–15 km off, which moves the prediction at 180–190 km by about 2.5 s. With 0.03 the window there is 2.34 s and
two clear P in the replay were never offered to their event. With 0.045 (2.76 s) both were taken, and neither the
locations nor the quiet hours changed.

A pick inside the window must still bring evidence: `ℓt + ℓa > 0`. So the closest pick does not win automatically
against a more probable one a little further off.

## Calibration

τ = 7 means odds of about 1100 : 1. Under noise alone the LLR reaches τ in at most a share `e^−τ` of independent
windows: with windows of 300 s, at most one false event in about four days (for τ = 5, about two a day).

**Data**: EarthScope records of 11 stations in Taiwan and Japan, with 18 USGS earthquakes of M 3.9–5.5, one
night and one day without a USGS event. The monitor and the desk ran on the same files.

| τ | USGS events found | Other events in their windows (monitor) | Night, day (monitor) |
|---|---|---|---|
| 3 | 18 of 18 | 5 | 1, 1 |
| 5 | 18 of 18 | 4 | 1, 1 |
| **7** | **18 of 18** | **3** | **1, 1** |
| 10 | 18 of 18 | 2 | 1, 1 |

The desk found the same 18, and one event each in the night and the day.

- LLR of the USGS events (smallest, median, largest): 16.6, 45.9, 198 when the monitor creates them, 28.0,
  49.5, 197 when it closes them; 14.2, 52.3, 187 on the desk. They are created 59–90 s after the origin.
- 7 and not 5: in the test `noise_makes_no_event` chance alignments reach 6.5, and in the real data a candidate of
  3 stations and M 1.7 had 5.3.
- 7 and not 10: a real M 2.4 foreshock had 8.1.
- `p_fail` of 0.02 or 0.05 made no difference.

This calibration ran with picker thresholds of 0.5 and 0.4. With today's lower ones only the replay under
[Picks feeding the associator](#picks-feeding-the-associator) was run: 11 of 11 events, and two in the quiet
hours with LLR 10.6 and 10.0.

**The false event** that the tests rebuild (`screenshot_at` in `qn-pipeline/tests/likelihood.rs`): a vote count had
accepted 3 stations and 5 phases at 172 km depth, beside stations with live data and no arrival. Scored with this model
(3 stations, 4 phases that fit) it has an LLR of −3.0 to −3.9: the time terms add up to about +9.5, the Occam factor is
−12.7.

## Out-of-network earthquakes

An earthquake that the network sees from one side has no node in the box. Without a node of its own its P picks were
fitted at the edge of the box, with an origin time up to 79 s too late. A second grid therefore covers the
surroundings. It runs after the box, on the picks that are left, and needs the models for that distance
(`ResolvedModel::far`).

| Grid setting (`OuterConfig`) | Value |
|---|---|
| Reach | 1100 km from the nearest station |
| Spacing | 0.2°, 0.3° from about 670 km, 0.45° from 1000 km (at most 5 % of the distance) |
| Depths | 10, 35, 70, 120, 200, 300 km |
| Travel times | the regional 1-D model to 1000 km, AK135 beyond; stations up to 2500 km |
| Seed | nodes within 150 s of the P |
| Longest travel time | 330 s |
| Tolerance | 2 s (P), 3 s (S) + 0.04 × travel time |
| Minimum | 6 P, 6 sites, 6 picks |

A candidate is located as the desk locates (`locate_beyond`): in the chosen model where it holds, in other regions' models and
in AK135. When its nearest station is more than 100 km away its depth is held at the default-depth grid's value, or at
33 km where that has none ([Depth](SEISMOLOGY.md#depth)). It is scored over the outer grid's volume and must
also pass `OuterJudge`:

| Gate | Value | Measured |
|---|---|---|
| P sites | ≥ 6 | with 5 no further earthquake was found, and one wrong event moved 803 km out |
| RMS | ≤ 2.0 s | declared events 0.21–1.26 s |
| Apparent velocity of the P front, over the model's | within a factor of 1.25 | real events 0.88–1.10; noise and plane waves 0.41, 0.52, 2.2, 35 |
| LLR | ≥ τ + 3 = 10 | declared events 13.0–31.3 |
| Epicentre | outside the box, within 1100 km | |

**When the box accepts a candidate**, the outer grid's candidate from the same seed is judged too. It takes its place
if it holds at least half of its picks and `LLR_far − LLR_box + ln(V_far / V_box) > 0`. Each Occam factor
divides by its own volume; the last term removes that advantage of the smaller box. Without it a M 5.1 in the Ryukyus
stayed a wrong event at the edge of the box.

**Result**: of 12 earthquakes of M ≥ 4.5 at 320–720 km from the nearest picked station, the 5 with at least 6 P picks were each
declared once, live and on the desk. The others had too few picks. The epicentres were 13–585 km off live and 39–593 km on
the desk, with gaps of 249–345°: P from one side gives the direction, not the distance. Two with 5 P became wrong events
in the box on the desk, 319 and 657 km off. The 11 events inside the network and the quiet hours did not change.

**Cost** for 685 stations with synthetic noise picks: 65,600 nodes beside the box's 41,000, 0.76 s to build once per
station list, and 237 ms more per association.

## Distant earthquakes in the monitor

`qn-pipeline/src/realtime/teleseism.rs`, settings `TeleConfig`. P picks of an earthquake further away than the grids reach
could still line up as a local event. The monitor locates such an earthquake with IASP91 from at least 5 stations
(residuals within 6 s, RMS ≤ 3 s). While it is active, a local candidate whose picks fit it is rejected and those
picks are set aside. An event of the associator within 600 km of it is kept: it is that earthquake.

This search reads only stations more than 900 km outside the grid, and at least 60 % of their picks must fit. A
network of Taiwan stations alone does not have it, only the plane-wave test.

Each event also gets a plane-wave test. If its P front crosses the network at 9 km/s or more and a plane fits about as
well as the location, the event is marked `suspect`. It is not removed.

## Monitor cycle

The app runs `MonitorSettings` (`qn-engine/src/monitor.rs`): a cycle every 30 s over the last 300 s. The defaults of
`MonitorConfig` in the pipeline, 15 s and 240 s, are overridden.

- Picks stay in the pool for 600 s, or for the window if that is longer. The same station and phase within 0.5 s is one
  pick.
- At least 4 instruments must have data.
- On macOS the shell holds a system activity while the monitor runs (`apps/desktop/src-tauri/src/nap.rs`). Without it App
  Nap slows the cycles down when the window is hidden.
- Two solutions are the same event when they share half of their picks, or lie within 5 s and 50 km.
- An event missing in 2 cycles in a row is withdrawn. It becomes final when its origin leaves the window, or when P and S have
  passed every station that is online, plus 15 s.

## Monitor wake-up on STA/LTA

An STA/LTA trigger on the live packets starts the next cycle early, so that an alert does not wait for the
30 s rhythm. **It only sets the time of a cycle. It makes no picks and is no evidence.** Keep it: STA/LTA picking was
removed, this was not.

| Setting (`qn-engine/src/monitor.rs`) | Value |
|---|---|
| Channel | vertical, 2–10 Hz (2 Hz high-pass at low sampling rates) |
| Windows | STA 0.5 s, LTA 10 s, on the squared samples |
| On, off | 3.5, 1.5 |
| Coincidence | 2 stations within 30 s |

The cycle does not start at once. It waits until the trigger's picks are [final](#live-picking-on-a-fixed-grid), 18–33 s
after the trigger, because an earlier cycle could not see them. Two cycles are at least 5 s apart, or one step
if that is shorter.

## Desk auto-pick

`integrate` in `qn-engine/src/auto.rs`, over the window the user chose:

1. **Replace** the automatic picks in the window. A new pick within 0.5 s of a kept one is not added.
2. **Absorb**: the events in or near the window take the free picks that belong to them, by the rule of
   [Steps](#steps). An edited event is not relocated; it is marked as having a stale origin.
3. **Associate** the picks that are left.
4. **Keep the location** the association gave each new event, in the monitor's model (the 3-D tables once built, else
   H14 1-D); unreliable solutions are dropped. Events that took picks are located again in that model. Then the
   magnitudes. The comparison of several models ([Location](SEISMOLOGY.md#location)) runs when the event is next
   located from the desk.

**The grid** is the Taiwan box, widened to 1° around the picked stations that lie within 300 km of it
(`GRID_STATION_REACH_KM`). Farther stations do not widen it: a larger volume is a stricter Occam factor for every event. If no
picked station is that near, the grid is the picked stations' box plus 1°.

If the best node of a solution lies on the edge, the grid widens on that side and the search runs again, at most 3 times
and at most 5° beyond the first box (`GRID_WIDEN_ROUNDS`, `GRID_WIDEN_CAP_DEG`). The wider search is kept if it
finds at least as many events.

## Output

An automatic event carries `detection` (`qn_core::Detection`), in the event JSON, in the automatic event's QuakeML and on
`qn_engine::WsEvent`:

| Field | Meaning |
|---|---|
| `llr` | the LLR, with the Occam factor |
| `magnitude` | M, if there was one |
| `silent` | up to 5 counting stations without a P: `station` and `pdet`, largest first |
| `plane_wave` | monitor only, from 4 stations: `apparent_velocity_km_s`, `back_azimuth_deg`, `rms_s`, `n_stations`, `suspect` |

Every judged candidate, accepted or not, is logged at debug level with its place, LLR, Occam factor, M, counts, RMS, silent
stations and the reason, for example `rejected (LLR)` or `rejected (outside the grid)`. The log targets are
`qn_engine::monitor` and `qn_engine::auto`.

## Known limits

- Amplitudes and silence count only within 150 km. A deep or offshore candidate whose stations are all farther is judged by
  its times and the Occam factor alone.
- The Occam factor depends on the size of the grid, so the desk is slightly stricter than the monitor.
- An earthquake just outside the box can be lost when its solution slips over the edge and it has fewer than 6 P picks.
- Sites are found by position only. Two copies of a station whose coordinates differ by more than 1 km count twice; separate
  sensors within 1 km count once.
