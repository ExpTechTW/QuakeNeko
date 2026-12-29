# The tsunami of 11 March 2011

`faults.csv`: the 55 sub-faults of Satake, Fujii, Harada & Namegaya (2013),
*Bull. Seismol. Soc. Am.* 103, 1473–1492, version 8.0, final slip. `lat`, `lon`
and `top_depth_km` are the upper corner at the start of the strike direction.
Source: <https://iisee.kenken.go.jp/staff/fujii/OffTohokuPacific2011/tsunami_inv.html>,
file `dispCDF55_ver8.0.in`.

`dart.csv`: residual sea level (tide removed) of four DART buoys, metres, every
60 s from the origin time 05:46:23 UTC. Resampled linearly from the event files of
NOAA/NCEI, public domain:
<https://www.ngdc.noaa.gov/hazard/dart/2011honshu_dart.html>. The first 20
minutes hold the shaking of the sea floor by the earthquake, not the tsunami.
