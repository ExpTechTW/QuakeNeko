# qn-engine fixtures

`frame_v1.bin` is a version-1 viewport frame produced by
`frame::tests::canonical` (`encode_frame` of a two-column row). The Rust
golden test (`golden_frame_matches_the_fixture`) compares `encode_frame`
against these bytes. The page's tests decode the same file
(`apps/desktop/src/engine/frame.test.ts` and others), and the shell's
smoke mode (`apps/desktop/src-tauri/src/modes.rs`) sends it.

Regenerate by writing `encode_frame` of `frame::tests::canonical` to this file
after an intentional layout change. The test compares with `include_bytes!`.

`frame_v1_kept.bin` is a two-line helicorder frame whose first line is kept
(`kept: true`, `count` 0, no samples), from `frame::tests::heli` as
`golden_kept_frame_matches_the_fixture` builds it. The TypeScript decoder
test (`apps/desktop/src/engine/frame.test.ts`) reads the same bytes.
Regenerate it the same way.

`frame_v1_patch.bin` is a wave frame whose spectrogram row sends a patch: the
grid is four columns of two bins from column 10, and the payload is only
columns 11 and 12 (`patch_k0: 11`, `patch_cols: 2`, `count` 2), from
`frame::tests::patch_frame` as `golden_patch_frame_matches_the_fixture`
builds it. Both fields are omitted on a whole grid, so the other two frames do
not have them. The TypeScript decoder test reads the same bytes. Regenerate it
the same way.

## Recorded Taiwan fixtures

Fetched once from EarthScope on 2026-11-08. These are archive records, not
synthetic samples.

- `taiwan.mseed` — Steim2 miniSEED, 2026-11-07T12:00:00Z through 12:03:00Z (about three minutes):
  - `TW.NACB`, `TW.SSLB`, `TW.YULB`, `TW.TPUB` channels `BHE`/`BHN`/`BHZ` at 20 Hz
  - `IU.TATO.00.BH1`/`BH2`/`BHZ` at 40 Hz
  - dataselect: `https://service.earthscope.org/fdsnws/dataselect/1/query`
  - also read by `crates/qn-picker/tests/phasenet.rs`
- `station.txt` — FDSN station service, `format=text`, `level=channel`, `net=TW,IU`, `sta=NACB,SSLB,YULB,TPUB,TATO` (the `sta=TATO` query also returns `TW.TATO`)
- `event_20261108_1350/` — a local earthquake near 13:50:40 UTC; see its README.

## Discord embeds

`discord/` holds the golden webhook payloads of the Discord notifications
(initial, update, final, withdrawn); see its README.

## Settings

`settings/` holds two settings archives and `sources/` a configured source
list; see their READMEs.
