# Report fonts

The location report image (`crates/qn-report`) draws text with these faces;
the desktop app bundles them as resources (`apps/desktop/src-tauri/tauri.conf.json`)
and `qn_engine::assets::load_report_fonts` loads them.

| file | use | source |
|---|---|---|
| `NotoSansCJKtc-Regular-subset.otf` | body text (regular) | Noto Sans CJK TC Regular 2.004, subset (below), 6,325 characters |
| `mplus-2p-bold.ttf` | titles, headline numbers (bold) | M+ 2p Bold 1.063a, whole, 8,559 characters |
| `NotoSansTC-Black-subset.ttf` | bold fallback for CJK | Noto Sans TC Black 2.004, subset (below), 8,995 characters |

The two Noto fonts are under the SIL Open Font License 1.1. M+ 2p Bold is under
the M+ Fonts Project's own terms: free to use, copy and distribute, modified or
not, commercially or not, without warranty. Each notice is in the font's `name`
table.

The regular subset keeps Big5 level 1 (5,401 common characters), Big5
symbols, Latin, general punctuation, arrows, mathematical operators, Greek,
CJK punctuation, full-width forms, and the township characters outside Big5
level 1 that the basemap names use (`坵埕庄碇芎莿萣`); hints and vertical and
layout tables are dropped (`tiny-skia` uses none). A test
(`the_regular_face_covers_every_literal_and_town_name`) checks it covers
every literal the report prints and every township name. Made with
HarfBuzz `hb-subset`:

```sh
hb-subset NotoSansCJKtc-Regular.otf --text-file=chars.txt \
  --name-IDs='*' --name-languages='*' --layout-features='' \
  --no-layout-closure --no-hinting \
  --drop-tables='VORG,vhea,vmtx,GSUB,GPOS,BASE,DSIG' \
  -o NotoSansCJKtc-Regular-subset.otf
```

where `chars.txt` holds those characters (Big5 by decoding its code ranges
`A440–C67E` and `A140–A3BF`).

The black subset is the last fallback of both weights, for names the program
does not choose (stations, catalogue places). It keeps what
`mplus-2p-bold.ttf` lacks of the regular subset's characters, Big5 (code page
950, levels 1 and 2), JIS X 0208 and `磘坔廍濓槺堃埗嫺峯羣双脚温畑沢` (Taiwanese
place names and variants outside both), made with the same options from
`NotoSansTC-Black.ttf`.
