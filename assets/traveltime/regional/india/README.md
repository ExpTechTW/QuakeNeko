# India: the National Center for Seismology's 1-D models

| id | model | Vp (km/s) from the top (km) | box (approximate) |
|---|---|---|---|
| `ncs_india` | NCS India, the general model | 5.78 @ 0, 6.58 @ 20, 8.19 @ 38.7, 8.30 @ 100 | 6–37° N, 68–98° E; stations within 1°, sources within 900 km |
| `ncs_delhi` | NCS Delhi | 5.72 @ 0, 6.61 @ 24, 8.22 @ 45 | 27.5–30° N, 76–78.5° E; 0.25°, 200 km |
| `ncs_chamoli` | NCS Chamoli (Garhwal Himalaya) | 3.5 @ 0, 5.0 @ 0.4, 5.2 @ 1.4, 6.0 @ 16.4, 8.33 @ 46.4 | 29.5–31° N, 78.5–80.5° E; 0.25°, 200 km |

Vs = Vp / 1.73 in all three; the last layer is a half-space. The boxes are
approximate (NCS prints none).

Source: the models the National Center for Seismology (Ministry of Earth
Sciences, Government of India) locates its bulletin with, as printed in its
monthly seismological bulletin, e.g. July 2024:
https://seismo.gov.in/sites/default/files/documents/bulletin_July_2024.pdf.
NCS locates with HYPOCENTER: Lienert, B. R., Berg, E. & Frazer, L. N.
(1986). HYPOCENTER: an earthquake location method using centered, scaled,
and adaptively damped least squares. *Bull. Seismol. Soc. Am.* 76, 771–783.

Licence: the values are facts printed in the bulletin, which states no
licence; they are cited above. The files (`ncs_india.vel.gz`,
`ncs_delhi.vel.gz`, `ncs_chamoli.vel.gz`: the values typed into the
catalogue's `.vel` format, `top vp` lines and a `vpvs 1.73` line,
gzip-compressed with `qn_velocity::gz::compress`) are AGPL-3.0-only as the
rest of QuakeNeko.
