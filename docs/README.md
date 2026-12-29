# Documents

What to read for which question. The code is the authority: when a document and the code disagree,
the document is wrong and should be corrected in the same commit as the change.

| Question | Document |
|---|---|
| What is QuakeNeko, how do I install and use it? | [README](../README.en.md) ([繁體中文](../README.md), [日本語](../README.ja.md), [한국어](../README.ko.md)) |
| How is the program built up, and how does a sample get from the network to the screen? | [ARCHITECTURE.md](ARCHITECTURE.md) |
| Who owns a setting or another piece of state, and how do I add one? | [STATE.md](STATE.md) |
| What does an exported settings file contain? | [SETTINGS_FORMAT.md](SETTINGS_FORMAT.md) |
| How should the user interface look and behave? | [DESIGN.md](DESIGN.md) |
| What rules does every chart follow? | [CHARTS.md](CHARTS.md) |
| How are arrivals picked, earthquakes located and magnitudes computed, and how far can I trust them? | [SEISMOLOGY.md](SEISMOLOGY.md) |
| How do picks become an event in automatic work? | [ASSOCIATION.md](ASSOCIATION.md) |
| How do I build, test and debug, and which `QN_*` variables exist? | [DEVELOPMENT.md](DEVELOPMENT.md) |
| How do I work on the desktop shell and its page? | [apps/desktop/README.md](../apps/desktop/README.md) |
| Where do the models, tables, fonts and maps come from? | [assets/README.md](../assets/README.md) |
| Where do the depths, slabs, tide gauges and coasts of the tsunami simulation come from? | [data/tsunami/README.md](../data/tsunami/README.md) |
| How are commits written, and how is a version released? | [commit.md](../commit.md) (Chinese) |

Test data is described by the `README.md` next to it, under `crates/<crate>/tests/fixtures/` and
`apps/desktop/e2e/fixtures/`.
