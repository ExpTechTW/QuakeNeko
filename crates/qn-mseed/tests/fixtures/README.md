# qn-mseed test fixtures

All expectations come from independent decoders, never from qn-mseed itself.

## Real records (EarthScope FDSN dataselect, fetched 2026-11-07, `curl -A "QuakeNeko/0.1"`)

`service.iris.edu` now 301-redirects to `service.earthscope.org`. EarthScope has
no TW `HH?` waveforms (BATS archives only `BH?`/`LH?` there), so the Taiwan
fixtures are `TW.NACB..BHZ` (20 Hz, empty location code).

| file | request |
|---|---|
| `anmo_bhz.mseed` | `https://service.earthscope.org/fdsnws/dataselect/1/query?net=IU&sta=ANMO&loc=00&cha=BHZ&start=2024-04-02T23:58:00&end=2024-04-03T00:00:00&nodata=404` — 10 × 512-byte Steim-2 records, B1000 + B1001, quality `M` |
| `tw_bhz.mseed` | `...?net=TW&sta=NACB&loc=--&cha=BHZ&start=2024-04-02T23:58:10&end=2024-04-02T23:59:10&nodata=404` — Hualien M7.4 near field: counts exceed 2^24 |
| `tw_bhz_q.mseed` | `...?net=TW&sta=NACB&loc=--&cha=BHZ&start=2025-06-01T00:00:00&end=2025-06-01T00:01:00&nodata=404` — B1000 + **B100** (20.000002 Hz f32 overriding factor/multiplier 32760/−1638), no B1001 |

## ObsPy-written variants (`make_fixtures.py`)

`make_fixtures.py` (ObsPy 1.4.2 from `ml-p-s-picking/venv`, run with
`python -I make_fixtures.py <dir>` in a scratch copy of the three files above)
writes, from the first 300 ANMO samples unless noted:

| file | encoding | record | byte order |
|---|---|---|---|
| `anmo_steim1_be.mseed` | Steim-1 | 512 | big |
| `anmo_steim2_le.mseed` | Steim-2 | 512 | little (header and data) |
| `anmo_int32_le.mseed` | INT32 | 512 | little |
| `anmo_int16_be.mseed` | INT16 (samples − 950) | 256 | big |
| `anmo_float32_be.mseed` | FLOAT32 (samples / 3.7) | 512 | big |
| `anmo_float64_le.mseed` | FLOAT64 (first 120 / 3.7) | 512 | little |
| `tw_steim2_4096.mseed` | Steim-2, all `tw_bhz` samples | 4096 | big |
| `text_log.mseed` | ASCII (encoding 0), rate 0, `XX.LOG..LOG` | 512 | big |

It then decodes **every** `*.mseed` record by record with ObsPy and writes
`<name>.expected.txt`: one `R` line (sequence number, quality, NSLC, start in
integer µs, `repr` of the sample rate, sample count, encoding, record length,
byte order) and one `S` line (all samples; text as hex) per record. Tests
assert exact equality (start compared as `round(start × 1e6)`).

## miniSEED 3 (`make_v3.py`)

`v3_mixed.mseed3` and `v3_mixed.expected.txt` were made with **pymseed 1.0.1
(libmseed 3.5.4)** installed into a throw-away venv (`pip install pymseed`),
`python -I make_v3.py <dir>`: two Steim-2 records with the ANMO samples, a
Steim-1 TW record (empty location, publication version 2, extra header
`{"FDSN":{"Time":{"Quality":80}}}`), INT32 with a nanosecond start, FLOAT32,
FLOAT64 with a negative (period-coded, 10 s) rate, INT16, TEXT, and an
extended channel code (`FDSN:XX_EXT__B_H_ZZ`). Variable record lengths. The
expected file holds pymseed's decoding: source id, start ns, rate, count,
encoding, length, publication version, CRC, flags, extra headers, samples.

## Writer cross-check (not a committed file)

`cargo test -p qn-mseed --test writer -- --ignored` writes the ANMO trace
(start shifted by 17 µs) with qn-mseed as Steim-2/512, Steim-1/4096,
INT32/512 and FLOAT32/512 into `target/qn-mseed-writer-check/`. Reading them
with ObsPy 1.4.2 (2026-11-07) gave, for all four: one trace, identical
samples, start offset exactly +17 000 ns, 40.0 Hz, `IU.ANMO.00.BHZ`.
