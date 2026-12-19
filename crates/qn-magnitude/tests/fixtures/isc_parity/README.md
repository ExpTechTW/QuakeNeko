# ISC station magnitudes — parity for `mb_of` and `ms_20_of`

`isc_station_magnitudes.csv` holds station amplitude readings and the station
magnitudes the ISC computed from them, for two events in the reviewed ISC
Bulletin. The test `tests/isc_parity.rs` recomputes each magnitude with
`qn_magnitude::mb_of` (IASPEI 2013 mb, Gutenberg & Richter Q) and
`qn_magnitude::ms_20_of` (IASPEI 2013 Ms_20).

## Source

International Seismological Centre (2026), On-line Bulletin,
<https://doi.org/10.31905/D808B830>, retrieved 2026-12-19 as ISF
(`COMPREHENSIVE`):

| event | region | ISC prime hypocentre | URL |
|---|---|---|---|
| 624496986 | Southeastern Afghanistan, 2022-06-21 20:54:37.15 UTC | 33.0269 N 69.5397 E, 16.0 km | <https://www.isc.ac.uk/cgi-bin/web-db-run?event_id=624496986&out_format=ISF&request=COMPREHENSIVE> |
| 624436273 | Peru-Brazil border region, 2022-06-08 00:55:46.33 UTC | 9.0738 S 71.2418 W, 619.2 km | <https://www.isc.ac.uk/cgi-bin/web-db-run?event_id=624436273&out_format=ISF&request=COMPREHENSIVE> |

Rows are the bulletin's arrival lines with phase `IAmb` and an `mb` station
magnitude (Δ 20°–100° only), and with phase `IAMs_20` and an `MS` station
magnitude. Columns: `event_id`, `scale` (`mb` or `Ms_20`), `station`,
`delta_deg` (`Dist`), `depth_km` (the ISC prime depth), `amplitude_nm`
(`Amp`, nm), `period_s` (`Per`), `isc_mag` (the station magnitude), copied as
printed. The deep Peru event has no `IAMs_20` readings.

Left out: two `IAMs_20` rows of the Afghanistan event, LIS (Δ 62.17°,
18109.5 nm, 19.3 s) and MORF (Δ 62.33°, 18491.7 nm, 19.6 s), whose printed
`MS` is 9.2 — not log(A/T) + 1.66 log Δ + 0.3 (6.25) for any reading of the
line; they look like a bulletin artefact.

## Tolerance

The ISC prints station magnitudes to 0.1, Amp to 0.1 nm, Per to 0.01 s and
Dist to 0.01°, so a magnitude recomputed from the printed line can differ
from the printed one by 0.05 plus the effect of rounding the inputs (at most
0.004 here). The remaining spread, at most 0.0044 (MD31, Δ 61.03°), is the
ISC working with its own unrounded hypocentre and distances. The test allows
0.06 per row and requires the mean difference to be within 0.01.

What the comparison checks: the formulas, the units (A in nm, T in s), and
the Gutenberg & Richter Q table with its bilinear interpolation over 20°–100°
and 0–700 km. It does not check the waveform measurement (WWSSN simulation,
peak-to-trough reading): the ISC does not measure these amplitudes, the
reporting agencies do.

The ISC accepts `IAMs_20` periods outside the 18–22 s that IASPEI requires for
Ms_20 (most rows here are 13–20 s); only the formula is compared, not the
period rule.
