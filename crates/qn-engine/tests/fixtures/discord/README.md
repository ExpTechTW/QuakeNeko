# Discord embed goldens

The webhook payloads (`payload_json`) the Discord notifications post for one
automatic event, as `ReportSnapshot::payload` writes them
(`crates/qn-engine/src/discord/embed.rs`):

| file | report | image attached |
|---|---|---|
| `initial.json` | 第 1 報, ML 4.26 | yes |
| `update.json` | 第 3 報, ML 4.34 | yes |
| `final.json` | 最終報 (report 5), ML 4.34 | no |
| `withdrawn.json` | 撤銷 (report 4), ML 2.96 | yes |

The event is the test snapshot `discord::embed::tests::snapshot`: origin
2026-12-21 06:03:05 UTC under 花蓮縣秀林鄉, display zone UTC+8, version
`26w50a`. Values are made up; nothing came from Discord.

Produced by the test itself:

```bash
QN_BLESS=1 cargo test -p qn-engine --lib the_four_reports_match_their_golden_json
```

then read by hand before committing (titles, colours, field values, the
`attachment://report.png` image only where an image is attached).
