//! Keyboard shortcuts: chord parsing/formatting, matching, user overrides and
//! conflict detection.
//!
//! Chords are written like `Mod+Shift+Z`, where `Mod` is ⌘ on macOS and Ctrl
//! elsewhere; `Ctrl` always means the physical Control key. Key names follow
//! [`egui::Key::from_name`] (`A`, `Num1`, `ArrowLeft`, `Comma`, `Plus`, `F1`, …).

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use egui::{Key, Modifiers};
use qn_waveview::{PickBindings, PickKey};

use crate::actions::Action;

/// Whether this build runs on macOS (for `Mod` and display).
pub const IS_MAC: bool = cfg!(target_os = "macos");

/// One key with modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyChord {
    /// `Mod`: ⌘ on macOS, Ctrl elsewhere.
    pub command: bool,
    /// The physical Control key (on macOS distinct from ⌘).
    pub ctrl: bool,
    /// Alt / Option.
    pub alt: bool,
    /// Shift.
    pub shift: bool,
    /// The key.
    pub key: Key,
}

impl KeyChord {
    /// A chord without modifiers.
    pub fn plain(key: Key) -> Self {
        Self {
            command: false,
            ctrl: false,
            alt: false,
            shift: false,
            key,
        }
    }

    /// Parses `Mod+Shift+K`, `ctrl+alt+Delete`, `Cmd+Comma`, `F5`, `+`. Case-insensitive
    /// modifiers; `Cmd`/`Command`/`Super`/`Meta` mean `Mod`.
    pub fn parse(s: &str) -> Option<KeyChord> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        // The key may itself be "+", so split off modifiers from the left only.
        let mut chord = KeyChord::plain(Key::A);
        let mut rest = s;
        while let Some((head, tail)) = rest.split_once('+') {
            if tail.is_empty() {
                break; // "Mod++" → key "+"
            }
            match head.trim().to_ascii_lowercase().as_str() {
                "mod" | "cmd" | "command" | "super" | "meta" | "⌘" => chord.command = true,
                "ctrl" | "control" | "⌃" => chord.ctrl = true,
                "alt" | "option" | "opt" | "⌥" => chord.alt = true,
                "shift" | "⇧" => chord.shift = true,
                _ => return None,
            }
            rest = tail;
        }
        chord.key = parse_key(rest.trim())?;
        Some(chord)
    }

    /// The canonical config spelling (`Mod+Shift+Z`).
    pub fn to_config_string(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.command {
            parts.push("Mod");
        }
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(self.key.name());
        parts.join("+")
    }

    /// A human-readable label for the platform (`⌘⇧Z` on macOS, `Ctrl+Shift+Z` elsewhere).
    pub fn display(&self, is_mac: bool) -> String {
        let key = match self.key {
            Key::ArrowLeft => "←",
            Key::ArrowRight => "→",
            Key::ArrowUp => "↑",
            Key::ArrowDown => "↓",
            Key::Enter if is_mac => "↩",
            Key::Backspace if is_mac => "⌫",
            Key::Delete if is_mac => "⌦",
            Key::Escape if is_mac => "⎋",
            k => k.symbol_or_name(),
        };
        let key = key
            .strip_prefix("Num")
            .filter(|d| d.len() == 1)
            .unwrap_or(key);
        if is_mac {
            let mut s = String::new();
            if self.ctrl {
                s.push('⌃');
            }
            if self.alt {
                s.push('⌥');
            }
            if self.shift {
                s.push('⇧');
            }
            if self.command {
                s.push('⌘');
            }
            s.push_str(key);
            s
        } else {
            let mut parts: Vec<&str> = Vec::new();
            if self.command || self.ctrl {
                parts.push("Ctrl");
            }
            if self.alt {
                parts.push("Alt");
            }
            if self.shift {
                parts.push("Shift");
            }
            parts.push(key);
            parts.join("+")
        }
    }

    /// Whether this chord is the key `key` pressed with modifiers `mods`.
    ///
    /// On macOS `Mod` is ⌘ and `Ctrl` the Control key; elsewhere both mean Control.
    /// Shift is ignored for keys that usually need it to be typed (`+`, `?`, …) unless the
    /// chord asks for it.
    pub fn matches(&self, mods: Modifiers, key: Key, is_mac: bool) -> bool {
        if key != self.key || mods.alt != self.alt {
            return false;
        }
        let shift_ok = mods.shift == self.shift || (!self.shift && shift_insensitive(key));
        if !shift_ok {
            return false;
        }
        if is_mac {
            mods.mac_cmd == self.command && mods.ctrl == self.ctrl
        } else {
            mods.ctrl == (self.command || self.ctrl)
        }
    }

    /// The chord as typed (for the keybinding editor's capture mode).
    pub fn from_event(mods: Modifiers, key: Key, is_mac: bool) -> KeyChord {
        KeyChord {
            command: if is_mac { mods.mac_cmd } else { mods.ctrl },
            ctrl: is_mac && mods.ctrl,
            alt: mods.alt,
            shift: mods.shift,
            key,
        }
    }

    /// The chord as a picking-widget binding (modifiers as egui patterns for the platform:
    /// `Mod` is [`Modifiers::COMMAND`], `Ctrl` the Control key).
    pub fn pick_key(&self, is_mac: bool) -> PickKey {
        let mut m = Modifiers {
            alt: self.alt,
            shift: self.shift,
            ..Modifiers::NONE
        };
        if is_mac {
            m.mac_cmd = self.command;
            m.command = self.command;
            m.ctrl = self.ctrl;
        } else if self.command || self.ctrl {
            m.ctrl = true;
            m.command = true;
        }
        PickKey::new(m, self.key)
    }

    /// Whether the chord has no modifiers (a bare key, which must not fire while typing).
    pub fn is_bare(&self) -> bool {
        !(self.command || self.ctrl || self.alt)
    }

    /// Whether the chord is a key alone, without even Shift.
    pub fn is_plain(&self) -> bool {
        self.is_bare() && !self.shift
    }
}

impl fmt::Display for KeyChord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display(IS_MAC))
    }
}

fn shift_insensitive(key: Key) -> bool {
    matches!(
        key,
        Key::Plus
            | Key::Equals
            | Key::Minus
            | Key::Colon
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::Pipe
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
    )
}

fn parse_key(s: &str) -> Option<Key> {
    if let Some(k) = Key::from_name(s) {
        return Some(k);
    }
    // Case-insensitive match on the canonical names (`arrowleft`, `num1`, `f5`, …).
    let lower = s.to_ascii_lowercase();
    Key::ALL.iter().copied().find(|k| {
        k.name().eq_ignore_ascii_case(&lower) || format!("{k:?}").eq_ignore_ascii_case(&lower)
    })
}

/// Shortcut table: defaults plus user overrides.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyBindings {
    map: BTreeMap<Action, Vec<KeyChord>>,
}

impl Default for KeyBindings {
    fn default() -> Self {
        let map = Action::ALL
            .iter()
            .map(|&a| {
                (
                    a,
                    a.default_chords()
                        .iter()
                        .filter_map(|c| KeyChord::parse(c))
                        .collect(),
                )
            })
            .collect();
        Self { map }
    }
}

impl KeyBindings {
    /// Defaults with the config overrides (`action id → chords`; an empty list unbinds).
    /// Returns the bindings and warnings for entries that could not be understood.
    pub fn from_overrides(overrides: &BTreeMap<String, Vec<String>>) -> (KeyBindings, Vec<String>) {
        let mut kb = KeyBindings::default();
        let mut warnings = Vec::new();
        for (id, chords) in overrides {
            let Some(action) = Action::from_id(id) else {
                warnings.push(format!("unknown action {id:?} in [keybindings]"));
                continue;
            };
            let mut parsed = Vec::new();
            for c in chords {
                match KeyChord::parse(c) {
                    Some(k) => parsed.push(k),
                    None => warnings.push(format!("cannot parse key chord {c:?} for {id}")),
                }
            }
            kb.map.insert(action, parsed);
        }
        (kb, warnings)
    }

    /// The overrides that differ from the defaults (what the config stores).
    pub fn to_overrides(&self) -> BTreeMap<String, Vec<String>> {
        let defaults = KeyBindings::default();
        self.map
            .iter()
            .filter(|(a, chords)| defaults.map.get(a) != Some(chords))
            .map(|(a, chords)| {
                (
                    a.id().to_string(),
                    chords.iter().map(KeyChord::to_config_string).collect(),
                )
            })
            .collect()
    }

    /// The chords bound to `action`.
    pub fn chords(&self, action: Action) -> &[KeyChord] {
        self.map.get(&action).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The first chord's display label, if any.
    pub fn label(&self, action: Action) -> Option<String> {
        self.chords(action).first().map(|c| c.to_string())
    }

    /// Replaces the chords of `action`.
    pub fn set(&mut self, action: Action, chords: Vec<KeyChord>) {
        self.map.insert(action, chords);
    }

    /// Restores the default chords of `action`.
    pub fn reset(&mut self, action: Action) {
        let d = KeyBindings::default();
        self.map.insert(action, d.chords(action).to_vec());
    }

    /// Every action bound to the key press, in declaration order.
    pub fn lookup(&self, mods: Modifiers, key: Key, is_mac: bool) -> Vec<Action> {
        Action::ALL
            .iter()
            .copied()
            .filter(|a| self.chords(*a).iter().any(|c| c.matches(mods, key, is_mac)))
            .collect()
    }

    /// The chord the wave views' picking state machine handles for `action`: its first one
    /// (with or without modifiers); `None` when the action is unbound.
    pub fn widget_chord(&self, action: Action) -> Option<KeyChord> {
        self.chords(action).first().copied()
    }

    /// The picking key bindings for qn-waveview's `PickController`, derived from the
    /// shortcut table so the keybinding editor drives picking: each slot takes its action's
    /// first chord (modifiers included), an unbound action leaves its slot empty, and every
    /// chord of "delete pick" goes to the widget. Further chords of a single-key slot stay
    /// with the app's shortcut handler.
    pub fn pick_bindings(&self) -> PickBindings {
        self.pick_bindings_for(IS_MAC)
    }

    /// [`Self::pick_bindings`] for a platform.
    pub fn pick_bindings_for(&self, is_mac: bool) -> PickBindings {
        let key = |a| self.widget_chord(a).map(|c| c.pick_key(is_mac));
        PickBindings {
            place_p: key(Action::PickP),
            place_s: key(Action::PickS),
            polarity_up: key(Action::PolarityUp),
            polarity_down: key(Action::PolarityDown),
            polarity_unknown: key(Action::PolarityUnknown),
            weights: [
                key(Action::Weight0),
                key(Action::Weight1),
                key(Action::Weight2),
                key(Action::Weight3),
                key(Action::Weight4),
            ],
            delete: self
                .chords(Action::DeletePick)
                .iter()
                .map(|c| c.pick_key(is_mac))
                .collect(),
            // Picks are per station and phase: placing a phase again is an upsert in the app.
            replace_same_phase: false,
            ..PickBindings::default()
        }
    }

    /// Whether `chord` triggering `action` is handled by the wave views' picking state
    /// machine (so the app must leave the key event to it).
    pub fn handled_by_widget(&self, action: Action, chord: &KeyChord) -> bool {
        if !action.is_widget_pick() {
            return false;
        }
        if action == Action::DeletePick {
            return self.chords(action).contains(chord);
        }
        self.widget_chord(action) == Some(*chord)
    }

    /// Chords bound to more than one action.
    pub fn conflicts(&self) -> Vec<(KeyChord, Vec<Action>)> {
        let mut by_chord: HashMap<KeyChord, Vec<Action>> = HashMap::new();
        for (&a, chords) in &self.map {
            for &c in chords {
                let v = by_chord.entry(c).or_default();
                if !v.contains(&a) {
                    v.push(a);
                }
            }
        }
        let mut out: Vec<_> = by_chord.into_iter().filter(|(_, v)| v.len() > 1).collect();
        out.sort();
        out
    }

    /// The actions (other than `action`) already using `chord`.
    pub fn conflicts_with(&self, action: Action, chord: &KeyChord) -> Vec<Action> {
        self.map
            .iter()
            .filter(|(a, cs)| **a != action && cs.contains(chord))
            .map(|(a, _)| *a)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(ctrl: bool, mac_cmd: bool, alt: bool, shift: bool, is_mac: bool) -> Modifiers {
        Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd,
            command: if is_mac { mac_cmd } else { ctrl },
        }
    }

    #[test]
    fn parse_and_format_round_trip() {
        for s in [
            "Mod+K",
            "Mod+Shift+Z",
            "Ctrl+Alt+Delete",
            "F5",
            "Plus",
            "Mod+Comma",
            "Left",
            "0",
            "Mod+1",
        ] {
            let c = KeyChord::parse(s).unwrap_or_else(|| panic!("{s}"));
            assert_eq!(c.to_config_string(), s);
            assert_eq!(KeyChord::parse(&c.to_config_string()), Some(c));
        }
    }

    #[test]
    fn parse_is_lenient() {
        assert_eq!(KeyChord::parse("cmd+k"), KeyChord::parse("Mod+K"));
        assert_eq!(
            KeyChord::parse(" shift + mod + z "),
            KeyChord::parse("Mod+Shift+Z")
        );
        assert_eq!(KeyChord::parse("Mod++").map(|c| c.key), Some(Key::Plus));
        assert_eq!(KeyChord::parse("+").map(|c| c.key), Some(Key::Plus));
        assert_eq!(
            KeyChord::parse("arrowleft").map(|c| c.key),
            Some(Key::ArrowLeft)
        );
        assert_eq!(KeyChord::parse("num3").map(|c| c.key), Some(Key::Num3));
        assert_eq!(KeyChord::parse("f12").map(|c| c.key), Some(Key::F12));
        assert_eq!(KeyChord::parse("Hyper+K"), None);
        assert_eq!(KeyChord::parse("Mod+NotAKey"), None);
        assert_eq!(KeyChord::parse(""), None);
    }

    #[test]
    fn platform_display() {
        let c = KeyChord::parse("Mod+Shift+Z").unwrap();
        assert_eq!(c.display(true), "⇧⌘Z");
        assert_eq!(c.display(false), "Ctrl+Shift+Z");
        assert_eq!(KeyChord::parse("ArrowLeft").unwrap().display(false), "←");
        assert_eq!(KeyChord::parse("Num1").unwrap().display(false), "1");
        assert_eq!(KeyChord::parse("Mod+Comma").unwrap().display(true), "⌘,");
    }

    #[test]
    fn matching_maps_mod_per_platform() {
        let c = KeyChord::parse("Mod+K").unwrap();
        assert!(c.matches(mods(false, true, false, false, true), Key::K, true));
        assert!(!c.matches(mods(true, false, false, false, true), Key::K, true)); // Ctrl on mac ≠ ⌘
        assert!(c.matches(mods(true, false, false, false, false), Key::K, false));
        assert!(!c.matches(mods(false, false, false, false, false), Key::K, false));
        assert!(!c.matches(mods(true, false, false, true, false), Key::K, false)); // extra shift
        let mac_ctrl = KeyChord::parse("Ctrl+K").unwrap();
        assert!(mac_ctrl.matches(mods(true, false, false, false, true), Key::K, true));
        assert!(mac_ctrl.matches(mods(true, false, false, false, false), Key::K, false));
        // Shift-insensitive symbol keys.
        let plus = KeyChord::parse("Plus").unwrap();
        assert!(plus.matches(mods(false, false, false, true, false), Key::Plus, false));
        let p = KeyChord::parse("P").unwrap();
        assert!(!p.matches(mods(false, false, false, true, false), Key::P, false));
    }

    #[test]
    fn from_event_is_inverse_of_matches() {
        for is_mac in [true, false] {
            let m = mods(!is_mac, is_mac, false, true, is_mac);
            let c = KeyChord::from_event(m, Key::Z, is_mac);
            assert!(c.matches(m, Key::Z, is_mac));
            assert_eq!(c.to_config_string(), "Mod+Shift+Z");
        }
    }

    #[test]
    fn defaults_have_no_conflicts_and_all_parse() {
        let kb = KeyBindings::default();
        assert!(kb.conflicts().is_empty(), "{:?}", kb.conflicts());
        for &a in Action::ALL {
            assert_eq!(kb.chords(a).len(), a.default_chords().len(), "{}", a.id());
        }
        assert!(kb.to_overrides().is_empty());
    }

    #[test]
    fn overrides_conflicts_and_lookup() {
        let mut o = BTreeMap::new();
        o.insert("locate".to_string(), vec!["P".to_string()]);
        o.insert("autopick".to_string(), vec![]);
        o.insert("bogus".to_string(), vec!["X".to_string()]);
        o.insert("magnitude".to_string(), vec!["Mod+???".to_string()]);
        let (kb, warnings) = KeyBindings::from_overrides(&o);
        assert_eq!(warnings.len(), 2);
        assert!(kb.chords(Action::AutoPick).is_empty());
        let conflicts = kb.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].1, vec![Action::PickP, Action::Locate]);
        let p = KeyChord::parse("P").unwrap();
        assert_eq!(kb.conflicts_with(Action::PickP, &p), vec![Action::Locate]);
        assert_eq!(
            kb.lookup(Modifiers::NONE, Key::P, false),
            vec![Action::PickP, Action::Locate]
        );
        let back = kb.to_overrides();
        assert_eq!(back.get("locate"), Some(&vec!["P".to_string()]));
        assert_eq!(back.get("autopick"), Some(&vec![]));
        assert!(!back.contains_key("bogus"));
        let mut kb2 = kb.clone();
        kb2.reset(Action::Locate);
        kb2.reset(Action::AutoPick);
        kb2.reset(Action::Magnitude);
        assert!(kb2.conflicts().is_empty());
        assert!(kb2.to_overrides().is_empty());
    }

    #[test]
    fn pick_bindings_follow_the_shortcut_table() {
        let kb = KeyBindings::default();
        let b = kb.pick_bindings();
        let plain = |k| Some(PickKey::plain(k));
        assert_eq!((b.place_p, b.place_s), (plain(Key::P), plain(Key::S)));
        assert_eq!(b.polarity_unknown, plain(Key::N));
        assert_eq!(b.weights[3], plain(Key::Num3));
        assert_eq!(
            b.delete,
            vec![PickKey::plain(Key::Delete), PickKey::plain(Key::Backspace)]
        );
        assert!(!b.replace_same_phase);
        let p = KeyChord::parse("P").unwrap();
        assert!(kb.handled_by_widget(Action::PickP, &p));
        assert!(!kb.handled_by_widget(Action::Locate, &KeyChord::parse("L").unwrap()));
        assert!(kb.handled_by_widget(Action::DeletePick, &KeyChord::parse("Backspace").unwrap()));

        let mut o = BTreeMap::new();
        o.insert(
            "pick_p".to_string(),
            vec!["Mod+P".to_string(), "F2".to_string()],
        );
        o.insert("pick_s".to_string(), vec!["Shift+S".to_string()]);
        o.insert("weight_0".to_string(), vec![]);
        let (kb, _) = KeyBindings::from_overrides(&o);
        // The first chord goes to the widget, modifiers and all; unbound slots are empty.
        let mac = kb.pick_bindings_for(true);
        assert_eq!(
            mac.place_p,
            Some(PickKey::new(
                Modifiers::MAC_CMD | Modifiers::COMMAND,
                Key::P
            ))
        );
        assert_eq!(mac.place_s, Some(PickKey::new(Modifiers::SHIFT, Key::S)));
        assert_eq!(mac.weights[0], None, "unbound");
        let pc = kb.pick_bindings_for(false);
        assert_eq!(
            pc.place_p,
            Some(PickKey::new(Modifiers::CTRL | Modifiers::COMMAND, Key::P))
        );
        assert!(kb.handled_by_widget(Action::PickP, &KeyChord::parse("Mod+P").unwrap()));
        assert!(
            !kb.handled_by_widget(Action::PickP, &KeyChord::parse("F2").unwrap()),
            "the second chord stays with the app"
        );
        assert!(kb.handled_by_widget(Action::PickS, &KeyChord::parse("Shift+S").unwrap()));
        assert!(!kb.handled_by_widget(Action::Weight0, &KeyChord::parse("Num0").unwrap()));
        // The widget's matching agrees with the app's for the platform.
        for is_mac in [true, false] {
            let b = kb.pick_bindings_for(is_mac);
            let pk = b.place_p.unwrap();
            let chord = KeyChord::parse("Mod+P").unwrap();
            let m = mods(!is_mac, is_mac, false, false, is_mac);
            assert!(chord.matches(m, Key::P, is_mac));
            assert!(pk.matches(Key::P, m), "is_mac {is_mac}");
            assert!(!pk.matches(Key::P, Modifiers::NONE));
        }
    }

    #[test]
    fn bare_keys() {
        assert!(KeyChord::parse("P").unwrap().is_bare());
        assert!(KeyChord::parse("Shift+P").unwrap().is_bare());
        assert!(!KeyChord::parse("Mod+P").unwrap().is_bare());
        assert!(KeyChord::parse("P").unwrap().is_plain());
        assert!(!KeyChord::parse("Shift+P").unwrap().is_plain());
    }
}
