# Recorded viewport frames

`live-120s.bin` and `archive-3h.bin` are version-1 `QNFR` frames of the eight
Taiwan BHZ rows (`TW` KMNB, NACB, SSLB, TPUB, TWGB, YHNB, YULB and `IU.TATO.00`).

`heli-6h.bin` is one helicorder of `TW.NACB..BHZ`: `line_s` 900, `lines` 24,
`end` null (it follows now), `px_width` 1200, `utc_offset_secs` 28800.
`spectro-30m.bin` is a viewport of that same channel, a spectrogram row and a
wave row, on a fixed 30-minute window ending four minutes before the clock,
with `px_width` 2000.
`xy-30m.bin` is a viewport of `TW.NACB..BHZ` with a spectra row and a
particle-motion row, on that same 30-minute window, with `px_width` 2000.

They were written by the desktop shell with `QN_RECORD=1`. That mode connects
to EarthScope (SeedLink `rtserve.earthscope.org:18000` and FDSN
`service.earthscope.org`). `live-120s.bin` is a fixed 120 s window ending four
minutes before the clock: the SeedLink tail does not cover two minutes, and
this is the newest window the archive has already closed. `archive-3h.bin` is
a live 3 h viewport. Both use `px_width` 2000 and are saved once every row is
column-mode and held data covers most of the span.

The helicorder is saved once every line except the newest two has a finite
column. The current line follows now, and the line before it can still overlap
the live tail. The spectrogram is saved once its row has `has_payload` and
held data covers at least 80% of the 30 minutes. Either of those is kept at
the latest after six minutes, and that wait is logged. `xy-30m.bin` is saved
only when both rows have `count > 0`; otherwise the wait is logged and the run
fails without writing it. The files stay under 500 KB.

Each file is written only when it is absent, so a later run does not replace
fixtures that are already there. The JSON of the `xy-30m.bin` recorded before
the XY rows took units was edited in place, its samples untouched: the axis
keys became `axis.psd_counts`, `axis.east_counts` and `axis.north_counts`, each
row gained `"units": "counts"`, and the tick lists the engine no longer sends
were dropped. Delete the file and record again to replace it.

Rebuild first, from `apps/desktop`:

```
CARGO_TARGET_DIR=../../target/cursor-tauri bun run tauri build --debug --no-bundle
QN_RECORD=1 ../../target/cursor-tauri/debug/quakeneko-desktop
```
