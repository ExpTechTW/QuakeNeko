# qn-magnitude data

## `iaspei2013_q_pz.csv`

The attenuation function Q(Δ, h) for vertical P waves (PZ) of Gutenberg &
Richter (1956), used by the IASPEI standard body-wave magnitudes mb and mB_BB
(`crates/qn-magnitude/src/q_table.rs`).

- **Source:** IASPEI Commission on Seismological Observation and
  Interpretation, Magnitude Working Group, *Summary of Magnitude Working Group
  recommendations on standard procedures for determining earthquake magnitudes
  from digital data* (2013 March 27), Table 2, p. 8–9:
  <http://www.iaspei.org/commissions/commission-on-seismological-observation-and-interpretation/Summary_WG_recommendations_20130327.pdf>
  (linked from <https://www.isc.ac.uk/standards/magnitudes/>), retrieved
  2026-12-19 (PDF SHA-256
  `364f747b4c0352f390e5128557317fdc25758eb2b1c16ef6736a5b72ffe96756`).
- **Digitisation:** by the standard's own account, "digitized in the 1960's
  from Figure 5 of Gutenberg and Richter (1956) and is used at the USGS/NEIC";
  the standard prints it as "a comma-delimited file, intended to be copied
  into applications, with the first two rows being header rows".
- **How this file was made:** the table's text was extracted from the PDF's
  text layer with `pdftotext -layout -f 8 -l 9` (Poppler), the page break's
  form feed and leading/trailing blanks removed; nothing else changed. 81 rows
  (Δ = 20°–100° in 1° steps) × 17 depths (0, 25, 50, 75, 100, 150, …, 700 km).
  Spot checks against the printed page and against the ISC Bulletin's
  station mb values (`tests/fixtures/isc_parity/`) agree.
- **Use:** "For D and focal-depth lying between tabulated values, Q is
  obtained by linear interpolation from the four neighboring tabulated
  values" (bilinear); no extrapolation outside the table.
