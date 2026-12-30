//! Seismic intensity scales as the app draws them: each scale's classes,
//! their colours and labels, which mark a station gets, the legend's steps
//! and the low-contrast ring rule.
//!
//! Everything here copies the frontend, which keeps one copy of these
//! colours for the map, the analysis window and the share images:
//! `apps/desktop/src/lib/intensityScale.ts` (the colour tables, the ring
//! rule) and `apps/desktop/src/map/intensity.ts` (`intensityMark`,
//! `legendSteps`, `badgeLabel`). A test reads both files and checks the
//! tables here against them.

use serde::{Deserialize, Serialize};

/// A class's fill and the text drawn on it, `0xRRGGBB`
/// (`ScaleStyle` in intensityScale.ts).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScaleStyle {
    pub bg: u32,
    pub fg: u32,
}

const fn style(bg: u32, fg: u32) -> ScaleStyle {
    ScaleStyle { bg, fg }
}

/// The 10-step scale's labels, as the engine writes them
/// (`qn_dsp::INTENSITY_LEVELS`; `INTENSITY_STEPS` in intensityScale.ts).
pub const INTENSITY_STEPS: [&str; 10] = ["0", "1", "2", "3", "4", "5-", "5+", "6-", "6+", "7"];

/// The 10-step scale's colours, index = step: the TREM palette
/// (`STEP_STYLES` in intensityScale.ts).
pub const STEP_STYLES: [ScaleStyle; 10] = [
    style(0x202020, 0xffffff),
    style(0x003264, 0xffffff),
    style(0x0064c8, 0xffffff),
    style(0x1e9632, 0xffffff),
    style(0xffc800, 0x000000),
    style(0xff9600, 0x000000),
    style(0xff6400, 0x000000),
    style(0xff0000, 0xffffff),
    style(0xc00000, 0xffffff),
    style(0x9600c8, 0xffffff),
];

/// JMA long-period ground-motion classes 0–4: class 0 is step 0's colour,
/// 1–4 TREM's (`LPGM_STYLES` in intensityScale.ts).
pub const LPGM_STYLES: [ScaleStyle; 5] = [
    STEP_STYLES[0],
    style(0x0040ff, 0xffffff),
    style(0xffe600, 0x000000),
    style(0xff2800, 0xffffff),
    style(0xa50021, 0xffffff),
];

/// USGS ShakeMap MMI colours, index = level (0 unused, 1 = I … 12 = XII),
/// for MMI and CSIS (`ROMAN_STYLES` in intensityScale.ts).
pub const ROMAN_STYLES: [ScaleStyle; 13] = [
    style(0xffffff, 0x000000),
    style(0xffffff, 0x000000),
    style(0xbfccff, 0x000000),
    style(0xbfccff, 0x000000),
    style(0xa0e6ff, 0x000000),
    style(0x80ffff, 0x000000),
    style(0x7aff93, 0x000000),
    style(0xffff00, 0x000000),
    style(0xffc800, 0x000000),
    style(0xff9100, 0x000000),
    style(0xff0000, 0xffffff),
    style(0xc80000, 0xffffff),
    style(0x800000, 0xffffff),
];

/// A station that measured something below the scale's first step: a grey
/// dot (`BELOW_SCALE_STYLE` in intensityScale.ts).
pub const BELOW_SCALE_STYLE: ScaleStyle = style(0x8a8f98, 0x000000);

/// The 10-step label each CWA pre-2020 class 0–7 is coloured as: 5 is the
/// new scale's 5-, 6 its 6- (`CWA_OLD_STEPS` in intensityScale.ts).
pub const CWA_OLD_STEPS: [&str; 8] = ["0", "1", "2", "3", "4", "5-", "6-", "7"];

/// The ring a low-contrast class mark gets: its width in px and the
/// `--foreground` opacity (`SCALE_RING` in intensityScale.ts).
pub const SCALE_RING_WIDTH_PX: f32 = 1.5;
pub const SCALE_RING_ALPHA: f32 = 0.6;

/// MMI / CSIS levels as Roman numerals, index = level.
const ROMAN: [&str; 13] = [
    "", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
];

/// The step's index (0–9) of an engine label, or `None`.
pub fn intensity_step_index(label: &str) -> Option<usize> {
    let label = label.trim();
    INTENSITY_STEPS.iter().position(|s| *s == label)
}

/// The 10-step scale's colours of an engine label; unknown labels get
/// step 0's.
pub fn intensity_step_style(label: &str) -> ScaleStyle {
    STEP_STYLES[intensity_step_index(label).unwrap_or(0)]
}

/// `v` rounded (as JavaScript's `Math.round` does for the values here) and
/// clamped to `lo..=hi`; `lo` when not finite.
fn class_index(v: f64, lo: usize, hi: usize) -> usize {
    if !v.is_finite() {
        return lo;
    }
    let r = (v + 0.5).floor();
    r.clamp(lo as f64, hi as f64) as usize
}

/// CWA pre-2020 class 0–7 colours (rounded, clamped): the 10-step
/// palette's.
pub fn cwa_old_style(cls: f64) -> ScaleStyle {
    intensity_step_style(CWA_OLD_STEPS[class_index(cls, 0, 7)])
}

/// JMA long-period ground-motion class 0–4 colours (clamped).
pub fn lpgm_class_style(cls: f64) -> ScaleStyle {
    LPGM_STYLES[class_index(cls, 0, 4)]
}

/// MMI / CSIS level 1–12 colours (clamped).
pub fn roman_level_style(level: f64) -> ScaleStyle {
    ROMAN_STYLES[class_index(level, 1, 12)]
}

/// A class label as TREM draws it on a badge: `5-` `5+` `6-` `6+` become
/// 5⁻ 5⁺ 6⁻ 6⁺; anything else is unchanged (`badgeLabel` in intensity.ts).
pub fn badge_label(label: &str) -> String {
    match label {
        "5-" => "5⁻".into(),
        "5+" => "5⁺".into(),
        "6-" => "6⁻".into(),
        "6+" => "6⁺".into(),
        other => other.to_string(),
    }
}

/// WCAG relative luminance of `0xRRGGBB`.
pub fn luminance(rgb: u32) -> f64 {
    let channel = |shift: u32| {
        let c = f64::from((rgb >> shift) & 0xff) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

/// Whether a class colour `fill` drawn on `surface` is below 3:1 there, so
/// its mark gets the ring (`scaleNeedsRing` in intensityScale.ts).
pub fn scale_needs_ring(fill: u32, surface: u32) -> bool {
    let (a, b) = (luminance(fill), luminance(surface));
    (a.max(b) + 0.05) / (a.min(b) + 0.05) < 3.0
}

/// One scale's reading at a station, as the engine sends it
/// (`qn_engine::intensity_map::ScaleReading`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScaleReadingInput {
    /// The continuous value: CWA / JMA instrumental intensity, the CWA
    /// pre-2020 reference value, JMA long-period `Sva` (cm/s), MMI / CSIS
    /// intensity.
    pub value: f64,
    /// The class as the scale writes it (`5-`, `3`, `VII`).
    pub class: String,
    /// The class's place on its scale.
    pub level: u8,
}

/// What a station gets on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// A ball filled with the class's colour, the class inside.
    Ball,
    /// Measured something, but below the scale's first felt step.
    Dot,
}

/// A station's mark on one scale (`IntensityMark` in intensity.ts).
#[derive(Debug, Clone, PartialEq)]
pub struct IntensityMark {
    pub kind: MarkKind,
    /// The class as the app labels it (`5⁻`, `VII`); empty for a dot.
    pub label: String,
    pub style: ScaleStyle,
    /// Orders the marks: higher classes are drawn on top; a dot is `-1`.
    pub rank: i32,
}

/// One felt step of a scale's legend, lowest first.
#[derive(Debug, Clone, PartialEq)]
pub struct LegendStep {
    pub label: String,
    pub style: ScaleStyle,
    /// The rank of the marks of this step.
    pub rank: i32,
}

/// The intensity scales, by the frontend's ids (`IntensityScaleId`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntensityScale {
    /// Taiwan CWA 2020.
    Cwa,
    /// Taiwan CWA before 2020.
    CwaOld,
    /// Japan JMA seismic intensity.
    Jma,
    /// Japan JMA long-period ground-motion classes.
    Lpgm,
    /// USGS Modified Mercalli intensity.
    Mmi,
    /// China CSIS (GB/T 17742-2020).
    Csis,
}

impl IntensityScale {
    /// Every scale, in the app's selector order.
    pub const ALL: [Self; 6] = [
        Self::Cwa,
        Self::CwaOld,
        Self::Jma,
        Self::Lpgm,
        Self::Mmi,
        Self::Csis,
    ];

    /// The scale of a frontend id (`cwa`, `cwa_old`, …), or `None`.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// The frontend's id.
    pub fn id(self) -> &'static str {
        match self {
            Self::Cwa => "cwa",
            Self::CwaOld => "cwa_old",
            Self::Jma => "jma",
            Self::Lpgm => "lpgm",
            Self::Mmi => "mmi",
            Self::Csis => "csis",
        }
    }

    /// The scale's name as the app shows it in zh-TW (`map.scale_*`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Cwa => "台灣 CWA 2020",
            Self::CwaOld => "CWA 舊制（2020 年以前）",
            Self::Jma => "日本 JMA 震度",
            Self::Lpgm => "日本 LPGM 長週期",
            Self::Mmi => "美國 USGS MMI",
            Self::Csis => "中國 CSIS 烈度",
        }
    }

    /// How the scale is read, in one line.
    pub fn method(self) -> &'static str {
        match self {
            Self::Cwa => {
                "CWA 2020 新制：三軸合成 PGA 未達 80 gal 時依 PGA 分 0–4 級，達 80 gal 起依 PGV 分級"
            }
            Self::CwaOld => {
                "CWA 舊制（2020 年以前）：僅依三軸中最大的單軸 PGA（未濾波、不合成）分 0–7 級"
            }
            Self::Jma => "JMA 計測震度：三軸加速度經 FL·FH·FF 濾波後合成，取累計 0.3 秒的值計算",
            Self::Lpgm => {
                "JMA 長週期地震動階級：依水平向絕對速度反應譜 Sva（週期 1.6–7.8 秒）分 0–4 級"
            }
            Self::Mmi => {
                "USGS MMI：依 Worden et al.（2012）由 PGA、PGV 換算，低烈度以 PGA、高烈度以 PGV 為主"
            }
            Self::Csis => {
                "中國 CSIS 烈度：依 GB/T 17742-2020，三軸經 0.1–10 Hz 帶通後由 PGA、PGV 計算"
            }
        }
    }

    /// What the continuous value of a reading is called.
    pub fn value_title(self) -> &'static str {
        match self {
            Self::Cwa | Self::CwaOld | Self::Jma => "計測震度",
            Self::Lpgm => "Sva (cm/s)",
            Self::Mmi | Self::Csis => "計測烈度",
        }
    }

    /// The continuous value as the app prints it: intensities floored to
    /// one decimal (CWA, JMA), `Sva` with three significant digits (LPGM),
    /// MMI and CSIS with one decimal; `—` when not finite.
    pub fn value_text(self, value: f64) -> String {
        if !value.is_finite() {
            return "—".into();
        }
        match self {
            Self::Cwa | Self::CwaOld | Self::Jma => floor1(value),
            Self::Lpgm => significant(value, 3),
            // `toFixed(1)`: a tie rounds up.
            Self::Mmi | Self::Csis => format!("{:.1}", (value * 10.0).round() / 10.0),
        }
    }

    /// The mark of `reading`, or `None` for none (no finite value, or
    /// nothing at all): `intensityMark` in intensity.ts.
    pub fn mark(self, reading: &ScaleReadingInput) -> Option<IntensityMark> {
        if !reading.value.is_finite() {
            return None;
        }
        let dot = IntensityMark {
            kind: MarkKind::Dot,
            label: String::new(),
            style: BELOW_SCALE_STYLE,
            rank: -1,
        };
        let ball = |label: String, style: ScaleStyle, rank: i32| IntensityMark {
            kind: MarkKind::Ball,
            label,
            style,
            rank,
        };
        let felt_or_dot = |felt: Option<IntensityMark>| {
            felt.or_else(|| (reading.value > 0.0).then(|| dot.clone()))
        };
        match self {
            Self::Cwa | Self::Jma => {
                let step = intensity_step_index(&reading.class)?;
                felt_or_dot((step > 0).then(|| {
                    ball(
                        badge_label(reading.class.trim()),
                        STEP_STYLES[step],
                        step as i32,
                    )
                }))
            }
            Self::CwaOld => {
                let class = reading.class.trim();
                let cls = match class.as_bytes() {
                    [c @ b'0'..=b'7'] => i32::from(c - b'0'),
                    _ => return None,
                };
                felt_or_dot(
                    (cls > 0).then(|| ball(cls.to_string(), cwa_old_style(f64::from(cls)), cls)),
                )
            }
            Self::Lpgm => {
                let cls = i32::from(reading.level);
                felt_or_dot((cls > 0).then(|| {
                    ball(
                        cls.min(4).to_string(),
                        lpgm_class_style(f64::from(cls)),
                        cls,
                    )
                }))
            }
            Self::Mmi | Self::Csis => {
                let level = i32::from(reading.level);
                match level {
                    0 => None,
                    1 => Some(dot),
                    _ => Some(ball(
                        reading.class.clone(),
                        roman_level_style(f64::from(level)),
                        level,
                    )),
                }
            }
        }
    }

    /// The legend's felt steps, lowest first: 1 … 7 for CWA and JMA, the
    /// CWA pre-2020 classes 1–7, the long-period classes 1–4, MMI II–X (the
    /// reading stops at X), CSIS II–XII (`legendSteps` in intensity.ts).
    pub fn legend_steps(self) -> Vec<LegendStep> {
        match self {
            Self::Cwa | Self::Jma => (1..INTENSITY_STEPS.len())
                .map(|i| LegendStep {
                    label: badge_label(INTENSITY_STEPS[i]),
                    style: STEP_STYLES[i],
                    rank: i as i32,
                })
                .collect(),
            Self::CwaOld => (1..=7)
                .map(|cls| LegendStep {
                    label: cls.to_string(),
                    style: cwa_old_style(f64::from(cls)),
                    rank: cls,
                })
                .collect(),
            Self::Lpgm => (1..=4)
                .map(|cls| LegendStep {
                    label: cls.to_string(),
                    style: lpgm_class_style(f64::from(cls)),
                    rank: cls,
                })
                .collect(),
            Self::Mmi | Self::Csis => {
                let top = if self == Self::Mmi { 10 } else { 12 };
                (2..=top)
                    .map(|level| LegendStep {
                        label: ROMAN[level as usize].to_string(),
                        style: roman_level_style(f64::from(level)),
                        rank: level,
                    })
                    .collect()
            }
        }
    }
}

/// `v` floored to one decimal after rounding to two, as the app prints an
/// instrumental intensity (`floor1` in shell/analysisView.ts).
fn floor1(v: f64) -> String {
    let tenths = ((v * 100.0).round() / 10.0).floor() / 10.0;
    format!("{tenths:.1}")
}

/// `v` with `sig` significant digits in plain decimals: the Rust twin of
/// `formatSignificant` (`lib/significant.ts`). 512.3, 12.34, 0.003400; a
/// value of `sig` or more integer digits whole (12345); `0`; `—`.
pub(crate) fn significant(v: f64, sig: usize) -> String {
    if !v.is_finite() {
        return "—".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    let digits = sig.max(1);
    if v.abs() >= 10f64.powi(digits as i32 - 1) {
        return format!("{v:.0}");
    }
    // Round first, so 999.96 becomes 1000 and takes no decimals.
    let sci = format!("{:.*e}", digits - 1, v);
    let rounded: f64 = sci.parse().unwrap_or(v);
    let exponent: i32 = sci
        .split('e')
        .nth(1)
        .and_then(|e| e.parse().ok())
        .unwrap_or(0);
    let decimals = (digits as i32 - 1 - exponent).clamp(0, 100) as usize;
    format!("{rounded:.decimals$}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_file(path: &str) -> String {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let content =
            std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("read {path}: {e}"));
        // The working tree may carry CRLF (core.autocrlf); the parity checks
        // below compare LF literals, so normalize line endings first.
        content.replace("\r\n", "\n").replace('\r', "\n")
    }

    /// The `{ bg: "#…", fg: "#…" }` entries of the TS array `name`, as
    /// `0xRRGGBB` pairs (a `STEP_STYLES[0] as ScaleStyle` entry is resolved
    /// through `STEP_STYLES`).
    fn ts_styles(ts: &str, name: &str) -> Vec<ScaleStyle> {
        let start = ts
            .find(&format!("const {name}"))
            .unwrap_or_else(|| panic!("{name} in intensityScale.ts"));
        let open = start + ts[start..].find("= [").expect("array") + 3;
        let close = open + ts[open..].find("\n]").expect("array end");
        let hex = |s: &str| u32::from_str_radix(s.trim_start_matches('#'), 16).expect("hex");
        ts[open..close]
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|line| {
                if line.starts_with("STEP_STYLES[0]") {
                    return STEP_STYLES[0];
                }
                let field = |key: &str| {
                    let at = line.find(&format!("{key}: \"")).expect("field") + key.len() + 3;
                    hex(&line[at..at + 7])
                };
                style(field("bg"), field("fg"))
            })
            .collect()
    }

    /// The Rust tables are the frontend's, colour for colour.
    #[test]
    fn the_tables_copy_intensity_scale_ts() {
        let ts = repo_file("apps/desktop/src/lib/intensityScale.ts");
        assert_eq!(ts_styles(&ts, "STEP_STYLES"), STEP_STYLES);
        assert_eq!(ts_styles(&ts, "LPGM_STYLES"), LPGM_STYLES);
        assert_eq!(ts_styles(&ts, "ROMAN_STYLES"), ROMAN_STYLES);
        assert!(
            ts.contains("BELOW_SCALE_STYLE: ScaleStyle = { bg: \"#8a8f98\", fg: \"#000000\" }")
        );
        assert!(ts.contains("SCALE_RING = { widthPx: 1.5, alpha: 0.6 }"));
        let quoted = |list: &[&str]| {
            list.iter()
                .map(|s| format!("  \"{s}\",\n"))
                .collect::<String>()
        };
        assert!(ts.contains(&quoted(&INTENSITY_STEPS)), "INTENSITY_STEPS");
        assert!(ts.contains(&quoted(&CWA_OLD_STEPS)), "CWA_OLD_STEPS");
    }

    /// The names are the app's zh-TW names, and every frontend id parses.
    #[test]
    fn the_scales_are_named_and_keyed_as_the_app() {
        let zh = repo_file("apps/desktop/src/i18n/locales/zh-TW.json");
        let intensity_ts = repo_file("apps/desktop/src/map/intensity.ts");
        for scale in IntensityScale::ALL {
            let key = format!("\"map.scale_{}\": \"{}\"", scale.id(), scale.name());
            assert!(zh.contains(&key), "{key}");
            assert!(
                intensity_ts.contains(&format!("  \"{}\",\n", scale.id())),
                "{} is a frontend id",
                scale.id()
            );
            assert_eq!(IntensityScale::from_id(scale.id()), Some(scale));
            assert!(!scale.method().is_empty());
        }
        assert_eq!(IntensityScale::from_id("CWA"), None);
        assert_eq!(IntensityScale::from_id("shindo"), None);
    }

    /// The ring rule: CWA 0 on the dark panel and the pale MMI levels on
    /// the light one are below 3:1; the strong colours are not.
    #[test]
    fn the_ring_rule_follows_the_contrast() {
        assert!(scale_needs_ring(0x202020, 0x0f1215));
        assert!(scale_needs_ring(0xffffff, 0xedeff1));
        assert!(!scale_needs_ring(0xff0000, 0x0f1215));
        assert!(!scale_needs_ring(0x003264, 0xedeff1));
        assert!((luminance(0xffffff) - 1.0).abs() < 1e-12);
        assert_eq!(luminance(0x000000), 0.0);
    }

    fn reading(value: f64, class: &str, level: u8) -> ScaleReadingInput {
        ScaleReadingInput {
            value,
            class: class.into(),
            level,
        }
    }

    /// Marks follow `intensityMark`: balls with the app's labels, a grey
    /// dot below the first step when something was measured, none for
    /// nothing at all or an unknown class.
    #[test]
    fn marks_follow_the_app() {
        let cwa = IntensityScale::Cwa;
        let m = cwa.mark(&reading(4.6, "5-", 5)).expect("a ball");
        assert_eq!(
            (m.kind, m.label.as_str(), m.style, m.rank),
            (MarkKind::Ball, "5⁻", style(0xff9600, 0x000000), 5)
        );
        assert_eq!(cwa.mark(&reading(6.2, "6+", 8)).expect("ball").label, "6⁺");
        assert_eq!(
            cwa.mark(&reading(0.3, "0", 0)).map(|m| m.kind),
            Some(MarkKind::Dot)
        );
        assert_eq!(cwa.mark(&reading(0.0, "0", 0)), None);
        assert_eq!(cwa.mark(&reading(f64::NAN, "3", 3)), None);
        assert_eq!(cwa.mark(&reading(3.0, "x", 3)), None);

        let old = IntensityScale::CwaOld;
        let m = old.mark(&reading(5.0, "6", 6)).expect("ball");
        assert_eq!((m.label.as_str(), m.style), ("6", STEP_STYLES[7]));
        assert_eq!(old.mark(&reading(5.0, "8", 8)), None);

        let lpgm = IntensityScale::Lpgm;
        let m = lpgm.mark(&reading(120.0, "4", 4)).expect("ball");
        assert_eq!(
            (m.label.as_str(), m.style, m.rank),
            ("4", LPGM_STYLES[4], 4)
        );
        assert_eq!(
            lpgm.mark(&reading(0.4, "0", 0)).map(|m| m.kind),
            Some(MarkKind::Dot)
        );

        let mmi = IntensityScale::Mmi;
        let m = mmi.mark(&reading(7.2, "VII", 7)).expect("ball");
        assert_eq!(
            (m.label.as_str(), m.style, m.rank),
            ("VII", ROMAN_STYLES[7], 7)
        );
        assert_eq!(
            mmi.mark(&reading(1.0, "I", 1)).map(|m| m.kind),
            Some(MarkKind::Dot)
        );
        assert_eq!(mmi.mark(&reading(0.0, "", 0)), None);
    }

    /// The legend's steps and the values as the app prints them.
    #[test]
    fn legends_and_values_read_like_the_app() {
        let labels = |s: IntensityScale| -> Vec<String> {
            s.legend_steps().into_iter().map(|l| l.label).collect()
        };
        assert_eq!(
            labels(IntensityScale::Cwa),
            ["1", "2", "3", "4", "5⁻", "5⁺", "6⁻", "6⁺", "7"]
        );
        assert_eq!(
            labels(IntensityScale::CwaOld),
            ["1", "2", "3", "4", "5", "6", "7"]
        );
        assert_eq!(labels(IntensityScale::Lpgm), ["1", "2", "3", "4"]);
        assert_eq!(labels(IntensityScale::Mmi).len(), 9);
        assert_eq!(
            labels(IntensityScale::Csis).last().map(String::as_str),
            Some("XII")
        );
        assert_eq!(
            IntensityScale::CwaOld.legend_steps()[5].style,
            STEP_STYLES[7]
        );

        assert_eq!(IntensityScale::Cwa.value_text(4.99), "4.9");
        assert_eq!(IntensityScale::Jma.value_text(4.996), "5.0");
        assert_eq!(IntensityScale::Lpgm.value_text(12.345), "12.3");
        assert_eq!(IntensityScale::Mmi.value_text(6.25), "6.3");
        assert_eq!(IntensityScale::Mmi.value_text(6.21), "6.2");
        assert_eq!(IntensityScale::Csis.value_text(f64::NAN), "—");
        assert_eq!(significant(312.4, 3), "312");
        assert_eq!(significant(0.01234, 3), "0.0123");
    }
}
