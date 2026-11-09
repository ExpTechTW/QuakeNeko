//! Internationalisation: English, 繁體中文, 日本語 and 简体中文.
//!
//! Locale files are embedded TOML under `src/i18n/locales/` (one per language). Tables
//! nest keys, so
//!
//! ```toml
//! [menu]
//! file = "File"
//! ```
//!
//! defines the key `menu.file`. Values may contain `{name}` placeholders, filled by
//! [`tr_args`]. Lookups fall back to English, then to the key itself.
//!
//! The current language is process-global so the whole UI switches live with
//! [`set_language`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// A supported UI language.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(from = "String", into = "String")]
pub enum Lang {
    /// English.
    #[default]
    En,
    /// Traditional Chinese (Taiwan).
    ZhTw,
    /// Japanese.
    Ja,
    /// Simplified Chinese.
    ZhCn,
}

impl Lang {
    /// Every language, in menu order.
    pub const ALL: [Lang; 4] = [Lang::En, Lang::ZhTw, Lang::Ja, Lang::ZhCn];

    /// BCP-47 code (`en`, `zh-TW`, `ja`, `zh-CN`).
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::ZhTw => "zh-TW",
            Lang::Ja => "ja",
            Lang::ZhCn => "zh-CN",
        }
    }

    /// The language's own name.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::ZhTw => "繁體中文",
            Lang::Ja => "日本語",
            Lang::ZhCn => "简体中文",
        }
    }

    /// Parses a code leniently (`zh_tw`, `zh-Hant`, `ja-JP`, …).
    pub fn from_code(code: &str) -> Option<Lang> {
        let c = code.trim().to_ascii_lowercase().replace('_', "-");
        match c.as_str() {
            "en" | "en-us" | "en-gb" | "english" => Some(Lang::En),
            "zh-tw" | "zh-hant" | "zh-hk" | "zh-hant-tw" => Some(Lang::ZhTw),
            "ja" | "ja-jp" | "jp" => Some(Lang::Ja),
            "zh-cn" | "zh-hans" | "zh" | "zh-sg" | "zh-hans-cn" => Some(Lang::ZhCn),
            _ if c.starts_with("en") => Some(Lang::En),
            _ if c.starts_with("ja") => Some(Lang::Ja),
            _ => None,
        }
    }

    /// The next language in [`Lang::ALL`] (wrapping).
    pub fn next(self) -> Lang {
        let i = Lang::ALL.iter().position(|&l| l == self).unwrap_or(0);
        Lang::ALL[(i + 1) % Lang::ALL.len()]
    }

    /// Whether the script needs CJK glyphs.
    pub fn is_cjk(self) -> bool {
        self != Lang::En
    }

    fn index(self) -> usize {
        self as usize
    }

    fn source(self) -> &'static str {
        match self {
            Lang::En => include_str!("locales/en.toml"),
            Lang::ZhTw => include_str!("locales/zh-TW.toml"),
            Lang::Ja => include_str!("locales/ja.toml"),
            Lang::ZhCn => include_str!("locales/zh-CN.toml"),
        }
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.native_name())
    }
}

impl From<String> for Lang {
    fn from(s: String) -> Self {
        Lang::from_code(&s).unwrap_or_default()
    }
}

impl From<Lang> for String {
    fn from(l: Lang) -> Self {
        l.code().to_string()
    }
}

type Table = HashMap<String, &'static str>;

/// Flattens nested TOML tables into dotted keys. Non-string leaves are ignored.
pub fn flatten(source: &str) -> Result<HashMap<String, String>, String> {
    let table: toml::Table = source.parse().map_err(|e: toml::de::Error| e.to_string())?;
    let mut out = HashMap::new();
    fn walk(prefix: &str, t: &toml::Table, out: &mut HashMap<String, String>) {
        for (k, v) in t {
            let key = if prefix.is_empty() {
                k.clone()
            } else {
                format!("{prefix}.{k}")
            };
            match v {
                toml::Value::String(s) => {
                    out.insert(key, s.clone());
                }
                toml::Value::Table(sub) => walk(&key, sub, out),
                _ => {}
            }
        }
    }
    walk("", &table, &mut out);
    Ok(out)
}

fn tables() -> &'static [Table; 4] {
    static TABLES: OnceLock<[Table; 4]> = OnceLock::new();
    TABLES.get_or_init(|| {
        Lang::ALL.map(|lang| match flatten(lang.source()) {
            Ok(map) => map
                .into_iter()
                .map(|(k, v)| (k, &*Box::leak(v.into_boxed_str())))
                .collect(),
            Err(e) => {
                log::error!("locale {} is malformed: {e}", lang.code());
                HashMap::new()
            }
        })
    })
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Sets the UI language for the whole process.
pub fn set_language(lang: Lang) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

/// The current UI language.
pub fn language() -> Lang {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Lang::ZhTw,
        2 => Lang::Ja,
        3 => Lang::ZhCn,
        _ => Lang::En,
    }
}

/// Interns a missing key so it can be returned as `&'static str` without leaking per call.
fn intern_missing(key: &str) -> &'static str {
    static MISSING: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let set = MISSING.get_or_init(|| Mutex::new(HashSet::new()));
    let mut set = set.lock();
    if let Some(s) = set.get(key) {
        return s;
    }
    log::warn!("missing translation key {key:?}");
    let leaked: &'static str = Box::leak(key.to_string().into_boxed_str());
    set.insert(leaked);
    leaked
}

/// The text for `key` in `lang`, falling back to English, then to the key itself.
pub fn tr_in(lang: Lang, key: &str) -> &'static str {
    let t = tables();
    t[lang.index()]
        .get(key)
        .or_else(|| t[Lang::En.index()].get(key))
        .copied()
        .unwrap_or_else(|| intern_missing(key))
}

/// The text for `key` in the current language.
pub fn tr(key: &str) -> &'static str {
    tr_in(language(), key)
}

/// Whether `key` exists in `lang` (without fallback).
pub fn has_key(lang: Lang, key: &str) -> bool {
    tables()[lang.index()].contains_key(key)
}

/// Every key defined for `lang`.
pub fn keys(lang: Lang) -> BTreeSet<&'static str> {
    // Keys are owned by the static tables, so borrowing them for 'static is sound.
    tables()[lang.index()].keys().map(|k| k.as_str()).collect()
}

/// Replaces `{name}` placeholders in `template` with the given values.
pub fn fill(template: &str, args: &[(&str, &dyn fmt::Display)]) -> String {
    let mut out = template.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), &value.to_string());
    }
    out
}

/// The text for `key` in the current language with `{name}` placeholders filled.
pub fn tr_args(key: &str, args: &[(&str, &dyn fmt::Display)]) -> String {
    fill(tr(key), args)
}

/// The `{placeholder}` names used in a template.
pub fn placeholders(template: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        match after.find('}') {
            Some(end) => {
                let name = &after[..end];
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    out.insert(name.to_string());
                }
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn every_locale_parses_and_has_the_same_keys() {
        let en = keys(Lang::En);
        assert!(en.len() > 200, "only {} keys", en.len());
        for lang in Lang::ALL {
            flatten(lang.source()).unwrap_or_else(|e| panic!("{}: {e}", lang.code()));
            let k = keys(lang);
            let missing: Vec<_> = en.difference(&k).collect();
            let extra: Vec<_> = k.difference(&en).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{}: missing {missing:?}, extra {extra:?}",
                lang.code()
            );
        }
    }

    #[test]
    fn spectrogram_names_and_a_single_latency_place() {
        assert_eq!(tr_in(Lang::ZhTw, "waves.view_spectrogram"), "頻譜圖");
        assert_eq!(tr_in(Lang::ZhCn, "waves.view_spectrogram"), "频谱图");
        assert_eq!(
            tr_in(Lang::Ja, "waves.view_spectrogram"),
            "スペクトログラム"
        );
        assert_eq!(tr_in(Lang::ZhTw, "action.view_spectrogram"), "頻譜圖");
        assert_eq!(tr_in(Lang::ZhCn, "action.view_spectrogram"), "频谱图");
        assert_eq!(
            tr_in(Lang::ZhTw, "tip.view_spectrogram"),
            "所選列的頻譜圖（Slash 或 G）"
        );
        assert_eq!(tr_in(Lang::ZhTw, "waves.view_spectra"), "頻譜");
        assert_eq!(tr_in(Lang::ZhCn, "waves.view_spectra"), "频谱");
        assert_eq!(tr_in(Lang::Ja, "waves.view_spectra"), "スペクトル");
        for lang in Lang::ALL {
            let s = tr_in(lang, "sources.link_stats");
            assert!(!s.contains("{t}"), "{} still names a latency", lang.code());
            assert!(s.contains("{pps}") && s.contains("{dropped}"));
            assert!(tr_in(lang, "status.latency").contains("{t}"));
        }
    }

    #[test]
    fn placeholders_match_across_locales_and_values_are_not_empty() {
        for key in keys(Lang::En) {
            let want = placeholders(tr_in(Lang::En, key));
            for lang in Lang::ALL {
                let v = tr_in(lang, key);
                assert!(!v.trim().is_empty(), "{}: {key} is empty", lang.code());
                assert_eq!(
                    placeholders(v),
                    want,
                    "{}: placeholders of {key}",
                    lang.code()
                );
            }
        }
    }

    #[test]
    fn translations_differ_from_english_for_cjk() {
        // A sanity check that the CJK files are really translated: most values must differ.
        for lang in [Lang::ZhTw, Lang::Ja, Lang::ZhCn] {
            let all = keys(Lang::En);
            let same = all
                .iter()
                .filter(|k| tr_in(lang, k) == tr_in(Lang::En, k))
                .count();
            assert!(
                same * 5 < all.len(),
                "{}: {same} of {} values identical to English",
                lang.code(),
                all.len()
            );
        }
    }

    #[test]
    fn terminology_is_correct() {
        assert_eq!(tr_in(Lang::ZhTw, "origin.depth"), "震源深度");
        assert_eq!(tr_in(Lang::ZhTw, "panel.map"), "地圖");
        assert!(tr_in(Lang::ZhTw, "magnitude.title").contains("規模"));
        assert!(tr_in(Lang::ZhCn, "magnitude.title").contains("震级"));
        assert!(tr_in(Lang::Ja, "magnitude.title").contains("マグニチュード"));
        assert!(tr_in(Lang::ZhTw, "origin.epicentre").contains("震央"));
        assert!(tr_in(Lang::ZhCn, "origin.epicentre").contains("震中"));
        assert!(tr_in(Lang::Ja, "origin.epicentre").contains("震央"));
        assert!(tr_in(Lang::ZhTw, "picks.polarity").contains("初動"));
        assert!(tr_in(Lang::ZhCn, "picks.polarity").contains("初动"));
        assert!(tr_in(Lang::ZhTw, "picks.station").contains("測站"));
        assert!(tr_in(Lang::ZhCn, "picks.station").contains("台站"));
        assert!(tr_in(Lang::Ja, "picks.station").contains("観測点"));
    }

    #[test]
    fn lookup_falls_back_to_english_then_key() {
        assert_eq!(tr_in(Lang::Ja, "no.such.key"), "no.such.key");
        assert_eq!(tr_in(Lang::Ja, "no.such.key"), "no.such.key"); // interned once
        assert_eq!(tr_in(Lang::En, "lang.name"), "English");
    }

    #[test]
    fn fill_replaces_named_placeholders() {
        assert_eq!(
            fill("{n} picks on {sta}", &[("n", &3), ("sta", &"HWA")]),
            "3 picks on HWA"
        );
        assert_eq!(fill("no args", &[]), "no args");
        assert_eq!(
            placeholders("{a} and {b_2} but not {not valid} or {"),
            ["a", "b_2"].map(String::from).into()
        );
    }

    #[test]
    fn language_codes_round_trip() {
        for l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
            assert_eq!(Lang::from(String::from(l)), l);
        }
        assert_eq!(Lang::from_code("zh_Hant"), Some(Lang::ZhTw));
        assert_eq!(Lang::from_code("en-AU"), Some(Lang::En));
        assert_eq!(Lang::from_code("fr"), None);
        assert_eq!(Lang::from("klingon".to_string()), Lang::En);
        assert_eq!(Lang::ZhCn.next(), Lang::En);
    }

    /// Collects `tr("…")`, `tr_args("…"` and `tr_in(…, "…")` literals from the sources.
    fn used_keys(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                used_keys(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for marker in ["tr(", "tr_args(", "tr_in("] {
                    let mut rest = text.as_str();
                    while let Some(pos) = rest.find(marker) {
                        // Require a non-identifier character before the call name.
                        let ok_prefix = rest[..pos]
                            .chars()
                            .last()
                            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                        let after = rest[pos + marker.len()..].trim_start();
                        let after = if marker == "tr_in(" {
                            after
                                .split_once(',')
                                .map(|(_, a)| a.trim_start())
                                .unwrap_or("")
                        } else {
                            after
                        };
                        if ok_prefix
                            && let Some(lit) = after.strip_prefix('"')
                            && let Some(end) = lit.find('"')
                        {
                            let key = &lit[..end];
                            let is_key = key.contains('.')
                                && key.chars().all(|c| {
                                    c.is_ascii_lowercase()
                                        || c.is_ascii_digit()
                                        || c == '_'
                                        || c == '.'
                                });
                            if is_key && key != "no.such.key" {
                                out.insert(key.to_string());
                            }
                        }
                        rest = &rest[pos + marker.len()..];
                    }
                }
            }
        }
    }

    #[test]
    fn every_key_used_in_the_source_exists() {
        let mut used = BTreeSet::new();
        used_keys(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut used,
        );
        assert!(used.len() > 50, "scanner found only {} keys", used.len());
        let missing: Vec<_> = used.iter().filter(|k| !has_key(Lang::En, k)).collect();
        assert!(
            missing.is_empty(),
            "keys used but missing from en.toml: {missing:?}"
        );
    }
}
