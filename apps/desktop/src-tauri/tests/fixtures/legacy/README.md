# Old shell settings files (before P17)

Synthetic copies of the two files the desktop shell wrote before its settings
moved into `quakeneko.db` (docs/STATE.md 3.4, P17). The unit tests copy them
into a temporary directory and migrate them; the user's real files are never
read.

- `window-state.json`: `<app_config_dir>/window-state.json`, a map of window
  label to bounds, written by the old `window_state::save_to_disk`
  (`serde_json::to_string_pretty` of `HashMap<String, WindowBounds>`). The
  `main` entry has the shape and size of the 105-byte file measured on the
  development Mac (docs/STATE.md PS4); `manual-1` is an extra label on a
  second screen to the left (negative `x`).
- `app-prefs.json`: `<app_config_dir>/app-prefs.json`, written by the old
  `gpu::save_prefs` (`serde_json::to_string_pretty` of `AppPrefs`) after the
  hardware-acceleration toggle was turned off.

Written by hand in exactly the format those writers produced.
