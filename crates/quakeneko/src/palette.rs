//! The command palette's fuzzy matcher (pure).
//!
//! A query matches a candidate when its characters appear in order
//! (case-insensitively). The best alignment is found by dynamic programming and
//! scored with bonuses for word starts, consecutive runs and a match at the very
//! start, and small penalties for gaps — so `"loc"` ranks *Locate* above
//! *Clear event* and `"sv"` finds *Save event*.

use crate::actions::Action;

/// A successful match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// Higher is better.
    pub score: i32,
    /// Character (not byte) indices of the matched characters in the candidate.
    pub indices: Vec<usize>,
}

const MATCH: i32 = 16;
const CONSECUTIVE: i32 = 14;
const WORD_START: i32 = 10;
const FIRST_CHAR: i32 = 8;
const CASE_EXACT: i32 = 1;
const GAP: i32 = 1;
const LEADING_GAP_MAX: i32 = 6;

fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '_' | '-' | '/' | '.' | ':' | '(' | ')' | '·' | '+')
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

/// Bonus for matching at position `j` of `chars`.
fn position_bonus(chars: &[char], j: usize) -> i32 {
    if j == 0 {
        return WORD_START + FIRST_CHAR;
    }
    let prev = chars[j - 1];
    let c = chars[j];
    if is_separator(prev) || (prev.is_lowercase() && c.is_uppercase()) {
        WORD_START
    } else if is_cjk(c) {
        WORD_START / 2
    } else {
        0
    }
}

fn eq_ci(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

/// Fuzzy-matches `query` against `candidate`. An empty query matches everything with score 0.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<FuzzyMatch> {
    let q: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            indices: Vec::new(),
        });
    }
    let c: Vec<char> = candidate.chars().collect();
    let (n, m) = (q.len(), c.len());
    if n > m {
        return None;
    }
    const NONE: i32 = i32::MIN / 4;
    // best[i][j]: best score with q[i] matched at c[j]; from[i][j]: where q[i-1] matched.
    let mut best = vec![vec![NONE; m]; n];
    let mut from = vec![vec![usize::MAX; m]; n];
    for j in 0..m {
        if eq_ci(q[0], c[j]) {
            let exact = if q[0] == c[j] { CASE_EXACT } else { 0 };
            best[0][j] =
                MATCH + position_bonus(&c, j) + exact - (j as i32 * GAP).min(LEADING_GAP_MAX);
        }
    }
    for i in 1..n {
        for j in i..m {
            if !eq_ci(q[i], c[j]) {
                continue;
            }
            let exact = if q[i] == c[j] { CASE_EXACT } else { 0 };
            let base = MATCH + position_bonus(&c, j) + exact;
            for k in (i - 1)..j {
                let prev = best[i - 1][k];
                if prev == NONE {
                    continue;
                }
                let s = if k + 1 == j {
                    prev + base + CONSECUTIVE
                } else {
                    prev + base - GAP * (j - k - 1) as i32
                };
                if s > best[i][j] {
                    best[i][j] = s;
                    from[i][j] = k;
                }
            }
        }
    }
    let (mut j, score) = best[n - 1]
        .iter()
        .enumerate()
        .filter(|(_, s)| **s != NONE)
        .max_by_key(|(j, s)| (**s, -(*j as i64)))
        .map(|(j, s)| (j, *s))?;
    let mut indices = vec![0; n];
    for i in (0..n).rev() {
        indices[i] = j;
        if i > 0 {
            j = from[i][j];
        }
    }
    Some(FuzzyMatch { score, indices })
}

/// One row of the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteEntry {
    /// The action.
    pub action: Action,
    /// Label in the current language.
    pub label: String,
    /// English label (so English queries work in any language).
    pub english: String,
    /// Shortcut hint.
    pub chord: Option<String>,
}

/// A ranked palette row.
#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    /// Index into the entries.
    pub index: usize,
    /// Score.
    pub score: i32,
    /// Matched character indices in `label` (empty when another field matched).
    pub label_indices: Vec<usize>,
}

/// Ranks entries for `query` (best first; ties keep the original order).
pub fn rank(query: &str, entries: &[PaletteEntry]) -> Vec<Ranked> {
    let mut out: Vec<Ranked> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, e)| {
            let label = fuzzy_match(query, &e.label).map(|m| (m.score, m.indices));
            let english = fuzzy_match(query, &e.english).map(|m| (m.score - 1, Vec::new()));
            let id = fuzzy_match(query, e.action.id()).map(|m| (m.score - 2, Vec::new()));
            [label, english, id]
                .into_iter()
                .flatten()
                .max_by_key(|(s, _)| *s)
                .map(|(score, label_indices)| Ranked {
                    index,
                    score,
                    label_indices,
                })
        })
        .collect();
    out.sort_by(|a, b| b.score.cmp(&a.score).then(a.index.cmp(&b.index)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(action: Action, label: &str) -> PaletteEntry {
        PaletteEntry {
            action,
            label: label.into(),
            english: label.into(),
            chord: None,
        }
    }

    #[test]
    fn subsequence_required() {
        assert!(fuzzy_match("lct", "Locate").is_some());
        assert!(fuzzy_match("xyz", "Locate").is_none());
        assert!(fuzzy_match("locatee", "Locate").is_none());
        assert_eq!(fuzzy_match("", "Anything").unwrap().score, 0);
        assert!(fuzzy_match("LOC", "locate").is_some());
    }

    #[test]
    fn indices_point_at_matched_chars() {
        let m = fuzzy_match("sev", "Save event").unwrap();
        // Best alignment: S(0) … e(5) v(6) — "ev" consecutive at a word start.
        assert_eq!(m.indices, vec![0, 5, 6]);
        let m = fuzzy_match("震央", "顯示震央").unwrap();
        assert_eq!(m.indices, vec![2, 3]);
    }

    #[test]
    fn word_starts_and_runs_beat_scattered_matches() {
        let a = fuzzy_match("loc", "Locate").unwrap().score;
        let b = fuzzy_match("loc", "Clear location cache").unwrap().score;
        let c = fuzzy_match("loc", "Follow live clock").unwrap().score;
        assert!(a > b, "{a} {b}");
        assert!(b > c, "{b} {c}");
        let camel = fuzzy_match("sp", "showPanel").unwrap().score;
        let plain = fuzzy_match("sp", "whisper").unwrap().score;
        assert!(camel > plain);
    }

    #[test]
    fn ranking_prefers_best_then_original_order() {
        let entries = vec![
            entry(Action::ClearEvent, "Clear event"),
            entry(Action::Locate, "Locate"),
            entry(Action::FollowLive, "Follow live"),
            entry(Action::SaveEvent, "Save event"),
        ];
        let r = rank("loc", &entries);
        assert_eq!(entries[r[0].index].action, Action::Locate);
        let r = rank("ev", &entries);
        assert_eq!(r.len(), 2);
        let twins = vec![
            entry(Action::ClearEvent, "Same"),
            entry(Action::SaveEvent, "Same"),
        ];
        let r = rank("sa", &twins);
        assert_eq!(r.iter().map(|r| r.index).collect::<Vec<_>>(), vec![0, 1]); // tie → original order
        let all = rank("", &entries);
        assert_eq!(
            all.iter().map(|r| r.index).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
    }

    #[test]
    fn english_and_id_fallbacks() {
        let e = PaletteEntry {
            action: Action::Locate,
            label: "定位".into(),
            english: "Locate".into(),
            chord: Some("L".into()),
        };
        let r = rank("locate", std::slice::from_ref(&e));
        assert_eq!(r.len(), 1);
        assert!(r[0].label_indices.is_empty());
        let r = rank("定位", std::slice::from_ref(&e));
        assert_eq!(r[0].label_indices, vec![0, 1]);
        let e2 = PaletteEntry {
            action: Action::ExportHypo71,
            label: "X".into(),
            english: "Y".into(),
            chord: None,
        };
        assert_eq!(rank("hypo71", std::slice::from_ref(&e2)).len(), 1);
    }
}
