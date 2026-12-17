//! Wildcard NSLC stream filter (`NET.STA.LOC.CHA`) for SeedLink, FDSN, and
//! WaveServer source configurations.
//!
//! Accepts comma-, semicolon-, or whitespace-separated patterns such as:
//! - `TW.*.*.BH?, IU.TATO.00.BH?`
//! - `TW.NACB..BHZ` (empty location)
//! - `TW.NACB.--.BHZ` (`--` treated as empty location)
//! - `TW` (shorthand for `TW.*.*.*`)
//! - `TW.NACB` (shorthand for `TW.NACB.*.*`)

use crate::fdsn::StationQuery;
use qn_core::Nslc;

/// A single wildcard pattern matching `NET.STA.LOC.CHA`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamPattern {
    pub net: String,
    pub sta: String,
    pub loc: String,
    pub cha: String,
}

impl StreamPattern {
    /// Parses one pattern token (`NET`, `NET.STA`, `NET.STA.CHA`, or `NET.STA.LOC.CHA`).
    pub fn parse(raw: &str) -> Option<Self> {
        let token = raw.trim();
        if token.is_empty() {
            return None;
        }
        let parts: Vec<&str> = token.split('.').collect();
        let (net, sta, loc, cha) = match parts.as_slice() {
            [net] => (*net, "*", "*", "*"),
            [net, sta] => (*net, *sta, "*", "*"),
            [net, sta, cha] => (*net, *sta, "*", *cha),
            [net, sta, loc, cha] => (*net, *sta, *loc, *cha),
            _ => return None,
        };
        let norm_loc = if loc == "--" { "" } else { loc };
        Some(Self {
            net: if net.is_empty() {
                "*".into()
            } else {
                net.to_uppercase()
            },
            sta: if sta.is_empty() {
                "*".into()
            } else {
                sta.to_uppercase()
            },
            loc: norm_loc.to_uppercase(),
            cha: if cha.is_empty() {
                "*".into()
            } else {
                cha.to_uppercase()
            },
        })
    }

    /// True when `nslc` matches all four pattern fields (the stream codes
    /// are upper-cased first).
    pub fn matches(&self, nslc: &Nslc) -> bool {
        field_match(&self.net, &nslc.net)
            && field_match(&self.sta, &nslc.sta)
            && loc_match(&self.loc, &nslc.loc)
            && field_match(&self.cha, &nslc.cha)
    }

    /// Returns the exact [`Nslc`] if the pattern contains no wildcards (`*`, `?`).
    pub fn as_exact_nslc(&self) -> Option<Nslc> {
        if has_glob(&self.net)
            || has_glob(&self.sta)
            || has_glob(&self.loc)
            || has_glob(&self.cha)
            || self.net.is_empty()
            || self.sta.is_empty()
            || self.cha.is_empty()
        {
            return None;
        }
        Some(Nslc::new(&self.net, &self.sta, &self.loc, &self.cha))
    }

    /// Converts this pattern into an FDSN `fdsnws-station` query.
    pub fn to_station_query(&self) -> StationQuery {
        StationQuery {
            network: (self.net != "*").then(|| self.net.clone()),
            station: (self.sta != "*").then(|| self.sta.clone()),
            location: if self.loc == "*" {
                None
            } else if self.loc.is_empty() {
                Some("--".into())
            } else {
                Some(self.loc.clone())
            },
            channel: (self.cha != "*").then(|| self.cha.clone()),
            ..Default::default()
        }
    }
}

/// Collection of wildcard stream patterns parsed from a user-supplied filter string.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamFilter {
    patterns: Vec<StreamPattern>,
}

impl StreamFilter {
    /// Parses a comma/semicolon/whitespace-separated filter string.
    pub fn parse(raw: &str) -> Self {
        let patterns = raw
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter_map(StreamPattern::parse)
            .collect();
        Self { patterns }
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// True if any pattern matches `nslc` (or if the filter is empty).
    pub fn matches(&self, nslc: &Nslc) -> bool {
        self.patterns.is_empty() || self.patterns.iter().any(|p| p.matches(nslc))
    }

    /// All non-wildcard exact NSLCs listed in the filter.
    pub fn exact_nslcs(&self) -> Vec<Nslc> {
        self.patterns
            .iter()
            .filter_map(StreamPattern::as_exact_nslc)
            .collect()
    }

    /// FDSN station queries covering every pattern in the filter.
    pub fn to_station_queries(&self) -> Vec<StationQuery> {
        self.patterns
            .iter()
            .map(StreamPattern::to_station_query)
            .collect()
    }
}

fn has_glob(s: &str) -> bool {
    s.contains('*') || s.contains('?')
}

fn loc_match(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    // "--" upper-cases to itself.
    let v = if value == "--" { "" } else { value };
    field_match(pattern, v)
}

/// `glob_match(pattern, &value.to_uppercase())`, without the allocation when
/// both sides are ASCII (there Unicode and ASCII upper-casing agree).
fn field_match(pattern: &str, value: &str) -> bool {
    if pattern.is_ascii() && value.is_ascii() {
        glob(pattern.as_bytes(), value.as_bytes(), b'*', b'?', |b| {
            b.to_ascii_uppercase()
        })
    } else {
        glob_match(pattern, &value.to_uppercase())
    }
}

/// Simple `*` and `?` glob matcher on ASCII/UTF-8 slices; `?` is one
/// character.
fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern.is_ascii() && text.is_ascii() {
        glob(pattern.as_bytes(), text.as_bytes(), b'*', b'?', |b| b)
    } else {
        let p: Vec<char> = pattern.chars().collect();
        let t: Vec<char> = text.chars().collect();
        glob(&p, &t, '*', '?', |c| c)
    }
}

/// Backtracking `star`/`any` glob over symbols; `fold` maps each text symbol
/// before it is compared with a literal pattern symbol.
fn glob<T: Copy + PartialEq>(p: &[T], t: &[T], star: T, any: T, fold: impl Fn(T) -> T) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == any || p[pi] == fold(t[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == star {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == star {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comma_and_space_patterns_and_matches_wildcards() {
        let f = StreamFilter::parse("TW.*.*.BH?, IU.TATO.00.BHZ; AM.R1234.--.EH?");
        assert_eq!(f.patterns.len(), 3);
        assert!(f.matches(&Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(f.matches(&Nslc::new("TW", "YULB", "00", "BHN")));
        assert!(!f.matches(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(f.matches(&Nslc::new("IU", "TATO", "00", "BHZ")));
        assert!(!f.matches(&Nslc::new("IU", "TATO", "10", "BHZ")));
        assert!(f.matches(&Nslc::new("AM", "R1234", "", "EHZ")));
        assert_eq!(f.exact_nslcs(), vec![Nslc::new("IU", "TATO", "00", "BHZ")]);
    }

    #[test]
    fn shorthand_patterns_expand_wildcards() {
        let f = StreamFilter::parse("TW, GE.APE");
        assert!(f.matches(&Nslc::new("TW", "SSLB", "", "BHZ")));
        assert!(f.matches(&Nslc::new("GE", "APE", "00", "HHN")));
        assert!(!f.matches(&Nslc::new("GE", "MORC", "", "BHZ")));
    }

    #[test]
    fn ascii_matching_folds_the_stream_case_only() {
        let f = StreamFilter::parse("tw.*.*.bh?");
        assert!(f.matches(&Nslc::new("TW", "NACB", "", "BHZ")));
        assert!(f.matches(&Nslc::new("tw", "nacb", "", "bhz")));
        assert!(!f.matches(&Nslc::new("TW", "NACB", "", "BHZX")));
        assert!(!f.matches(&Nslc::new("TWX", "NACB", "", "BHZ")));
        let f = StreamFilter::parse("TW.NAC?.--.*");
        assert!(f.matches(&Nslc::new("TW", "NACB", "", "HHZ")));
        assert!(!f.matches(&Nslc::new("TW", "NACBX", "", "HHZ")));
        assert!(!f.matches(&Nslc::new("TW", "NACB", "00", "HHZ")));
        // A stored "--" location counts as empty.
        let dashed = Nslc {
            loc: "--".into(),
            ..Nslc::new("TW", "NACB", "", "BHZ")
        };
        assert!(f.matches(&dashed));
        assert!(StreamFilter::parse("TW.NACB..BHZ").matches(&dashed));
        assert!(!StreamFilter::parse("TW.NACB.00.BHZ").matches(&dashed));
        // Patterns built by hand are not upper-cased: lower-case letters in
        // them never match (the stream side is upper-cased).
        let p = StreamPattern {
            net: "tw".into(),
            sta: "*".into(),
            loc: "*".into(),
            cha: "*".into(),
        };
        assert!(!p.matches(&Nslc::new("tw", "NACB", "", "BHZ")));
        let p = StreamPattern {
            net: "T*".into(),
            ..p
        };
        assert!(p.matches(&Nslc::new("tw", "NACB", "", "BHZ")));
        // An empty filter matches everything.
        assert!(StreamFilter::parse(" ,; ").matches(&Nslc::new("X", "Y", "", "Z")));
    }

    #[test]
    fn non_ascii_patterns_and_streams_use_unicode_case_and_chars() {
        // Unicode upper-casing of both sides.
        let f = StreamFilter::parse("TW.\u{f1}*");
        assert_eq!(f.patterns[0].sta, "\u{d1}*");
        assert!(f.matches(&Nslc::new("TW", "\u{f1}acb", "", "BHZ")));
        assert!(f.matches(&Nslc::new("TW", "\u{d1}", "", "BHZ")));
        assert!(!f.matches(&Nslc::new("TW", "nacb", "", "BHZ")));
        // `?` is one character, not one byte.
        let f = StreamFilter::parse("TW.?ACB");
        assert!(f.matches(&Nslc::new("TW", "\u{f1}ACB", "", "BHZ")));
        assert!(f.matches(&Nslc::new("TW", "\u{6771}acb", "", "BHZ")));
        assert!(!f.matches(&Nslc::new("TW", "ACB", "", "BHZ")));
        assert!(!f.matches(&Nslc::new("TW", "\u{f1}\u{f1}ACB", "", "BHZ")));
        // Upper-casing may lengthen the stream code: "ß" becomes "SS".
        let f = StreamFilter::parse("XX.SS?");
        assert!(f.matches(&Nslc::new("XX", "\u{df}a", "", "BHZ")));
        assert!(!f.matches(&Nslc::new("XX", "\u{df}", "", "BHZ")));
        // A non-ASCII pattern against ASCII streams.
        let f = StreamFilter::parse("TW.\u{c9}*");
        assert!(!f.matches(&Nslc::new("TW", "EACB", "", "BHZ")));
        assert!(f.matches(&Nslc::new("TW", "\u{e9}acb", "", "BHZ")));
        let f = StreamFilter::parse("TW.A\u{c9}?");
        assert!(!f.matches(&Nslc::new("TW", "AEX", "", "BHZ")));
        assert!(!f.matches(&Nslc::new("TW", "AE", "", "BHZ")));
        assert!(f.matches(&Nslc::new("TW", "a\u{e9}x", "", "BHZ")));
        // Non-ASCII location and channel codes.
        let f = StreamFilter::parse("TW.NACB.\u{e9}?.*");
        assert!(f.matches(&Nslc::new("TW", "NACB", "\u{c9}1", "BHZ")));
        assert!(!f.matches(&Nslc::new("TW", "NACB", "E1", "BHZ")));
    }

    #[test]
    fn glob_matching() {
        for (p, t, want) in [
            ("", "", true),
            ("*", "", true),
            ("**", "", true),
            ("?", "", false),
            ("", "a", false),
            ("a*c", "abbc", true),
            ("a*c", "abbd", false),
            ("a*b*c", "aXbYc", true),
            ("a*b", "aXbYb", true),
            ("a*b", "aXbY", false),
            ("*b", "bbb", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
            ("ab", "AB", false),
            ("*", "*", true),
            ("a*", "a*", true),
            ("?", "*", true),
            ("A?", "A\u{d1}", true),
            ("A??", "A\u{d1}", false),
            ("A*\u{d1}", "Axx\u{d1}", true),
            ("\u{d1}?", "\u{d1}\u{6771}", true),
            ("\u{d1}", "N", false),
            ("\u{d1}*", "", false),
            ("N", "\u{d1}", false),
        ] {
            assert_eq!(glob_match(p, t), want, "{p:?} vs {t:?}");
        }
    }

    #[test]
    fn converts_to_fdsn_queries() {
        let f = StreamFilter::parse("TW.*.--.BH?");
        let qs = f.to_station_queries();
        assert_eq!(qs.len(), 1);
        assert_eq!(qs[0].network.as_deref(), Some("TW"));
        assert_eq!(qs[0].station, None);
        assert_eq!(qs[0].location.as_deref(), Some("--"));
        assert_eq!(qs[0].channel.as_deref(), Some("BH?"));
    }
}
