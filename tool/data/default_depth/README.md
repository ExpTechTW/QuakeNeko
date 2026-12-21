# Default-depth grid builder

`build.py` builds `assets/depth/default_depth_0p5.csv.gz`, the 0.5° grid of
median earthquake depths that `qn_pipeline::default_depth` reads. What the
file holds, the filter rules and the coverage are in
[`assets/depth/README.md`](../../../assets/depth/README.md).

```bash
python3 -I tool/data/default_depth/build.py --cache DIR
```

- Python 3 standard library only; `-I` keeps the interpreter isolated from
  the current directory and the user's site packages.
- `--cache DIR` (required) keeps the raw ComCat CSV chunks and
  `manifest.json` (which chunks make up each year, their row counts and the
  date they were fetched). Keep it outside the repository. A rerun with a
  complete cache does not touch the network and writes the same file, byte
  for byte.
- `--offline` fails instead of downloading a missing chunk.
- `--out PATH` writes elsewhere (default: the asset).

The only host it talks to is the USGS FDSN event service,
`https://earthquake.usgs.gov/fdsnws/event/1/` (`count` and `query`). It
fetches one year per request; a year the `count` method puts above 18000
events (the service refuses queries matching more than 20000) is fetched a
month at a time, a month a day at a time. Requests are sequential with a
pause of at least 1 s between them; HTTP 429 and 5xx answers and network
errors are retried up to five times with exponential backoff from 5 s (or the
server's `Retry-After`). The full download in December 2026 took 129
requests (a `count` and a `query` for each of 64 chunks, and the `count` that
split 2025 into months) and about five minutes.

The script exits with status 1 when the gzip file is larger than 1 MB.
