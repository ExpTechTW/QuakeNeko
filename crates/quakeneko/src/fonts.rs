//! Fonts: embedded Inter (UI), Inter SemiBold (headings) and JetBrains Mono (times and
//! numbers), plus a CJK fallback found at runtime among the system fonts so that
//! 繁體中文, 简体中文 and 日本語 render.
//!
//! The CJK preference order depends on the UI language (Traditional, Simplified or
//! Japanese glyph shapes). When no CJK font is installed the UI still works; CJK
//! text then shows replacement glyphs.

use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily};

use crate::i18n::Lang;

/// Inter Regular (SIL OFL 1.1, see `assets/fonts/Inter-LICENSE.txt`).
pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
/// Inter SemiBold (SIL OFL 1.1).
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");
/// JetBrains Mono Regular (SIL OFL 1.1, see `assets/fonts/JetBrainsMono-OFL.txt`).
pub const JETBRAINS_MONO: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");

/// The font family used for headings.
pub const HEADING: &str = "heading";

/// The heading font family.
pub fn heading_family() -> FontFamily {
    FontFamily::Name(HEADING.into())
}

/// System CJK families in preference order for a language.
pub fn cjk_candidates(lang: Lang) -> Vec<&'static str> {
    const TC: &[&str] = &[
        "PingFang TC",
        ".PingFang UI TC",
        ".PingFang TC",
        "Heiti TC",
        "Microsoft JhengHei",
        "Microsoft JhengHei UI",
        "Noto Sans CJK TC",
        "Noto Sans TC",
        "Source Han Sans TC",
        "Source Han Sans TW",
    ];
    const SC: &[&str] = &[
        "PingFang SC",
        ".PingFang UI SC",
        ".PingFang SC",
        "Hiragino Sans GB",
        "Heiti SC",
        "Microsoft YaHei",
        "Microsoft YaHei UI",
        "Noto Sans CJK SC",
        "Noto Sans SC",
        "Source Han Sans SC",
        "Source Han Sans CN",
        "WenQuanYi Micro Hei",
        "WenQuanYi Zen Hei",
    ];
    const JP: &[&str] = &[
        "Hiragino Sans",
        "Hiragino Kaku Gothic ProN",
        ".PingFang UI JA",
        "Yu Gothic UI",
        "Yu Gothic",
        "Meiryo",
        "Noto Sans CJK JP",
        "Noto Sans JP",
        "Source Han Sans JP",
        "IPAexGothic",
        "TakaoPGothic",
    ];
    const ANY: &[&str] = &[
        "Arial Unicode MS",
        "Droid Sans Fallback",
        "Noto Sans CJK KR",
        "Apple SD Gothic Neo",
    ];
    let order: [&[&str]; 3] = match lang {
        Lang::Ja => [JP, TC, SC],
        Lang::ZhCn => [SC, TC, JP],
        Lang::ZhTw | Lang::En => [TC, SC, JP],
    };
    order
        .iter()
        .flat_map(|l| l.iter().copied())
        .chain(ANY.iter().copied())
        .collect()
}

/// A CJK font loaded from the system.
#[derive(Clone)]
pub struct CjkFont {
    /// Family name found.
    pub family: String,
    /// Font file contents.
    pub data: Arc<Vec<u8>>,
    /// Face index inside a collection (`.ttc`).
    pub index: u32,
}

impl std::fmt::Debug for CjkFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CjkFont")
            .field("family", &self.family)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// Font files the system keeps outside the folders font scanners look in. macOS ships
/// PingFang (its CJK UI font) only in a private framework, so a plain scan of the font
/// folders never sees it and falls back to the older, larger Heiti.
pub fn extra_font_files() -> &'static [&'static str] {
    if cfg!(target_os = "macos") {
        &[
            "/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Reserved/PingFangUI.ttc",
        ]
    } else {
        &[]
    }
}

fn system_db() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        for path in extra_font_files() {
            let p = std::path::Path::new(path);
            if !p.exists() {
                continue;
            }
            match db.load_font_file(p) {
                Ok(()) => log::info!("font database: added {path}"),
                Err(e) => log::warn!("font database: cannot read {path}: {e}"),
            }
        }
        log::info!("font database: {} faces", db.len());
        db
    })
}

/// A face as the CJK matching sees it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceName {
    /// Family names (any language).
    pub families: Vec<String>,
    /// PostScript name (tells text faces from display or watch ones).
    pub post_script_name: String,
    /// Weight class (400 = regular).
    pub weight: u16,
    /// The face has outlines egui can draw (`glyf`, `CFF ` or `CFF2`). macOS 26 ships
    /// PingFang with Apple's `hvgl` outlines only, which egui's rasteriser cannot read.
    pub outlines: bool,
}

impl FaceName {
    /// How well the face suits body text (lower is better): text faces before display
    /// and watch variants, then the weight nearest regular.
    fn text_rank(&self) -> (u8, u16) {
        let ps = self.post_script_name.to_ascii_lowercase();
        let variant = u8::from(ps.contains("display")) + 2 * u8::from(ps.contains("watch"));
        (variant, self.weight.abs_diff(400))
    }
}

/// Whether face `index` of a font file (`.ttf`/`.otf`, or a `.ttc` collection) has outlines
/// egui can draw: a `glyf`, `CFF ` or `CFF2` table.
pub fn has_drawable_outlines(data: &[u8], index: u32) -> bool {
    let be32 = |o: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(o..o + 4)?.try_into().ok()?))
    };
    let be16 = |o: usize| -> Option<u16> {
        Some(u16::from_be_bytes(data.get(o..o + 2)?.try_into().ok()?))
    };
    let check = || -> Option<bool> {
        let offset = if data.get(..4)? == b"ttcf" {
            be32(12 + 4 * index as usize)? as usize
        } else {
            0
        };
        let n = be16(offset + 4)? as usize;
        Some((0..n).any(|i| {
            let rec = offset + 12 + 16 * i;
            matches!(data.get(rec..rec + 4), Some(b"glyf" | b"CFF " | b"CFF2"))
        }))
    };
    check().unwrap_or(false)
}

/// The face to use: the first candidate family any drawable face has (case-insensitive)
/// wins; of its faces, the best for body text. Returns the face's position and the family
/// matched.
pub fn pick_face<'c>(candidates: &[&'c str], faces: &[FaceName]) -> Option<(usize, &'c str)> {
    candidates.iter().find_map(|&want| {
        faces
            .iter()
            .enumerate()
            .filter(|(_, f)| f.outlines)
            .filter(|(_, f)| f.families.iter().any(|n| n.eq_ignore_ascii_case(want)))
            .min_by_key(|(_, f)| f.text_rank())
            .map(|(i, _)| (i, want))
    })
}

/// Finds the best installed CJK font for `lang`, or `None`.
pub fn find_cjk_font(lang: Lang) -> Option<CjkFont> {
    let db = system_db();
    let candidates = cjk_candidates(lang);
    // Only faces of candidate families are looked at (and only their table directories
    // read, to tell drawable outlines from `hvgl`-only faces).
    let infos: Vec<&fontdb::FaceInfo> = db
        .faces()
        .filter(|f| {
            f.families
                .iter()
                .any(|(n, _)| candidates.iter().any(|c| n.eq_ignore_ascii_case(c)))
        })
        .collect();
    let names: Vec<FaceName> = infos
        .iter()
        .map(|f| {
            let outlines = db
                .with_face_data(f.id, has_drawable_outlines)
                .unwrap_or(false);
            FaceName {
                families: f.families.iter().map(|(n, _)| n.clone()).collect(),
                post_script_name: f.post_script_name.clone(),
                weight: f.weight.0,
                outlines,
            }
        })
        .collect();
    let mut skipped: Vec<&str> = names
        .iter()
        .filter(|f| !f.outlines)
        .filter_map(|f| f.families.first().map(String::as_str))
        .collect();
    skipped.sort_unstable();
    skipped.dedup();
    if !skipped.is_empty() {
        log::info!(
            "CJK fonts without outlines egui can draw (skipped): {}",
            skipped.join(", ")
        );
    }
    if let Some((i, family)) = pick_face(&candidates, &names) {
        let face = infos[i];
        if let Some((data, index)) =
            db.with_face_data(face.id, |data, index| (data.to_vec(), index))
        {
            let file = match &face.source {
                fontdb::Source::File(p) => p.display().to_string(),
                #[allow(unreachable_patterns)]
                fontdb::Source::SharedFile(p, _) => p.display().to_string(),
                _ => "memory".into(),
            };
            log::info!(
                "CJK fallback font for {}: {family} — {} (face {index} of {file}, {} MB)",
                lang.code(),
                face.post_script_name,
                data.len() / 1_000_000
            );
            return Some(CjkFont {
                family: family.to_string(),
                data: Arc::new(data),
                index,
            });
        }
    }
    log::warn!("no CJK system font found; Chinese/Japanese text will not render");
    None
}

/// The font definitions: Inter / JetBrains Mono first, then the CJK fallback, then egui's
/// built-in fonts (which supply emoji and icon glyphs).
pub fn font_definitions(cjk: Option<&CjkFont>) -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    defs.font_data.insert(
        "Inter".into(),
        Arc::new(FontData::from_static(INTER_REGULAR)),
    );
    defs.font_data.insert(
        "Inter SemiBold".into(),
        Arc::new(FontData::from_static(INTER_SEMIBOLD)),
    );
    defs.font_data.insert(
        "JetBrains Mono".into(),
        Arc::new(FontData::from_static(JETBRAINS_MONO)),
    );
    let builtin_prop = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let builtin_mono = defs
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    let mut cjk_name = Vec::new();
    if let Some(c) = cjk {
        let mut fd = FontData::from_owned((*c.data).clone());
        fd.index = c.index;
        defs.font_data.insert("cjk".into(), Arc::new(fd));
        cjk_name.push("cjk".to_string());
    }
    let chain = |first: &[&str], rest: &[String]| -> Vec<String> {
        first
            .iter()
            .map(|s| s.to_string())
            .chain(cjk_name.iter().cloned())
            .chain(rest.iter().cloned())
            .collect()
    };
    defs.families
        .insert(FontFamily::Proportional, chain(&["Inter"], &builtin_prop));
    defs.families.insert(
        FontFamily::Monospace,
        chain(&["JetBrains Mono"], &builtin_mono),
    );
    defs.families.insert(
        heading_family(),
        chain(&["Inter SemiBold", "Inter"], &builtin_prop),
    );
    defs
}

/// Installs the fonts for `lang` (looking up the system CJK font once per language).
pub fn install(ctx: &egui::Context, lang: Lang) {
    type Cache = parking_lot::Mutex<Vec<(Lang, Option<CjkFont>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let cjk = {
        let mut c = cache.lock();
        match c.iter().find(|(l, _)| *l == lang) {
            Some((_, f)) => f.clone(),
            None => {
                let f = find_cjk_font(lang);
                c.push((lang, f.clone()));
                f
            }
        }
    };
    ctx.set_fonts(font_definitions(cjk.as_ref()));
}

/// Installs only the embedded fonts (no system lookup): for tests and headless use.
pub fn install_embedded(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions(None));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_fonts_are_real_truetype() {
        for data in [INTER_REGULAR, INTER_SEMIBOLD, JETBRAINS_MONO] {
            assert!(data.len() > 100_000);
            assert_eq!(&data[..4], &[0, 1, 0, 0]);
        }
    }

    #[test]
    fn candidate_order_follows_language() {
        assert_eq!(cjk_candidates(Lang::ZhTw)[0], "PingFang TC");
        assert_eq!(cjk_candidates(Lang::ZhCn)[0], "PingFang SC");
        assert_eq!(cjk_candidates(Lang::Ja)[0], "Hiragino Sans");
        assert!(cjk_candidates(Lang::En).contains(&"Noto Sans CJK TC"));
        let all = cjk_candidates(Lang::Ja);
        let mut dedup = all.clone();
        dedup.sort();
        dedup.dedup();
        assert_eq!(dedup.len(), all.len());
    }

    fn face(family: &str, ps: &str, weight: u16) -> FaceName {
        FaceName {
            families: vec![family.into()],
            post_script_name: ps.into(),
            weight,
            outlines: true,
        }
    }

    /// The faces of macOS's PingFangUI.ttc (as listed by its name tables) plus the fonts a
    /// scan of the font folders finds.
    fn mac_faces() -> Vec<FaceName> {
        vec![
            face("Heiti TC", "STHeitiTC-Light", 300),
            face("Hiragino Sans", "HiraginoSans-W3", 300),
            face(".PingFang UI SC", ".PingFangUIDisplaySC-Regular", 500),
            face(".PingFang UI TC", ".PingFangUIDisplayTC-Regular", 500),
            face(".PingFang UI TC", ".PingFangUITextTC-Regular", 500),
            face(
                ".PingFang UI Watch TC",
                ".PingFangUIWatchTextTC-Regular",
                500,
            ),
            face(".PingFang UI JA", ".PingFangUITextJA-Regular", 500),
            face("PingFang SC", "PingFangSC-Regular", 500),
            face("PingFang TC", "PingFangTC-Regular", 500),
        ]
    }

    #[test]
    fn pingfang_is_preferred_once_its_file_is_loaded() {
        let faces = mac_faces();
        let tc = cjk_candidates(Lang::ZhTw);
        assert_eq!(pick_face(&tc, &faces), Some((8, "PingFang TC")));
        let sc = cjk_candidates(Lang::ZhCn);
        assert_eq!(pick_face(&sc, &faces), Some((7, "PingFang SC")));
        // Japanese keeps Hiragino; without it, PingFang's Japanese UI face.
        let ja = cjk_candidates(Lang::Ja);
        assert_eq!(pick_face(&ja, &faces), Some((1, "Hiragino Sans")));
        let no_hiragino: Vec<FaceName> = faces
            .iter()
            .filter(|f| !f.families[0].starts_with("Hiragino"))
            .cloned()
            .collect();
        let (i, fam) = pick_face(&ja, &no_hiragino).unwrap();
        assert_eq!(fam, ".PingFang UI JA");
        assert_eq!(no_hiragino[i].post_script_name, ".PingFangUITextJA-Regular");
        // Only the hidden UI family (older systems): its text face, not display/watch.
        let ui_only: Vec<FaceName> = faces
            .iter()
            .filter(|f| f.families[0] != "PingFang TC")
            .cloned()
            .collect();
        let (i, fam) = pick_face(&tc, &ui_only).unwrap();
        assert_eq!(fam, ".PingFang UI TC");
        assert_eq!(ui_only[i].post_script_name, ".PingFangUITextTC-Regular");
        // Without the PingFang file: the old fallback, gracefully.
        let scanned: Vec<FaceName> = faces
            .iter()
            .filter(|f| !f.families[0].contains("PingFang"))
            .cloned()
            .collect();
        assert_eq!(pick_face(&tc, &scanned), Some((0, "Heiti TC")));
        assert_eq!(pick_face(&tc, &[]), None);
        // macOS 26: PingFang's faces carry only `hvgl` outlines, which egui cannot draw.
        let hvgl: Vec<FaceName> = faces
            .iter()
            .map(|f| FaceName {
                outlines: !f.families[0].contains("PingFang"),
                ..f.clone()
            })
            .collect();
        assert_eq!(pick_face(&tc, &hvgl), Some((0, "Heiti TC")));
        assert_eq!(pick_face(&sc, &hvgl), pick_face(&sc, &scanned));
        // Matching ignores case.
        assert_eq!(
            pick_face(&["pingfang tc"], &faces),
            Some((8, "pingfang tc"))
        );
        if cfg!(target_os = "macos") {
            assert!(extra_font_files()[0].ends_with("PingFangUI.ttc"));
        }
    }

    #[test]
    fn drawable_outlines_are_detected() {
        assert!(has_drawable_outlines(INTER_REGULAR, 0));
        assert!(has_drawable_outlines(JETBRAINS_MONO, 0));
        // A one-face collection whose only outline table is `hvgl`.
        let mut ttc = b"ttcf\0\x02\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        ttc.extend_from_slice(&[0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0]);
        for tag in [b"cmap", b"hvgl"] {
            ttc.extend_from_slice(tag);
            ttc.extend_from_slice(&[0; 12]);
        }
        assert!(!has_drawable_outlines(&ttc, 0));
        let glyf = ttc.len() - 16;
        ttc[glyf..glyf + 4].copy_from_slice(b"glyf");
        assert!(has_drawable_outlines(&ttc, 0));
        assert!(!has_drawable_outlines(&ttc, 5), "no such face");
        assert!(!has_drawable_outlines(b"junk", 0));
        // The real file, where present (macOS 26 ships it with `hvgl` outlines only).
        if let Some(path) = extra_font_files().first()
            && let Ok(data) = std::fs::read(path)
        {
            let n = u32::from_be_bytes(data[8..12].try_into().unwrap());
            let drawable = (0..n).filter(|&i| has_drawable_outlines(&data, i)).count();
            eprintln!("{path}: {drawable} of {n} faces drawable");
        }
    }

    #[test]
    fn definitions_put_inter_first_and_keep_fallbacks() {
        let defs = font_definitions(None);
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], "Inter");
        assert!(prop.len() > 1, "built-in emoji fallbacks kept");
        assert_eq!(defs.families[&FontFamily::Monospace][0], "JetBrains Mono");
        assert_eq!(defs.families[&heading_family()][0], "Inter SemiBold");
        let fake = CjkFont {
            family: "Fake".into(),
            data: Arc::new(INTER_REGULAR.to_vec()),
            index: 0,
        };
        let defs = font_definitions(Some(&fake));
        assert_eq!(defs.families[&FontFamily::Proportional][1], "cjk");
        assert_eq!(defs.families[&FontFamily::Monospace][1], "cjk");
    }

    /// Non-ASCII, non-CJK characters in the string literals of `src/**/*.rs` and in the English
    /// locale: every icon and symbol the UI may draw.
    fn symbols_used() -> std::collections::BTreeSet<char> {
        fn walk(dir: &std::path::Path, out: &mut std::collections::BTreeSet<char>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs" || x == "toml")
                    && !p.ends_with("fonts.rs")
                {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let is_locale = p.extension().is_some_and(|x| x == "toml");
                    if is_locale && !p.ends_with("en.toml") {
                        continue;
                    }
                    for line in text.lines().filter(|l| {
                        !l.trim_start().starts_with("//") && !l.trim_start().starts_with('#')
                    }) {
                        let mut in_str = false;
                        let mut prev = ' ';
                        for c in line.chars() {
                            if c == '"' && prev != '\\' {
                                in_str = !in_str;
                            } else if in_str && !c.is_ascii() && !is_cjk_char(c) {
                                out.insert(c);
                            }
                            prev = c;
                        }
                    }
                }
            }
        }
        let mut out = std::collections::BTreeSet::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut out,
        );
        out
    }

    fn is_cjk_char(c: char) -> bool {
        matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
    }

    #[test]
    fn every_symbol_in_the_ui_has_a_glyph_without_system_fonts() {
        let ctx = egui::Context::default();
        install_embedded(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        let symbols = symbols_used();
        assert!(symbols.contains(&'—'), "scanner works");
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            heading_family(),
        ] {
            let missing: String = ctx.fonts_mut(|f| {
                symbols
                    .iter()
                    .copied()
                    .filter(|&c| !f.has_glyph(&egui::FontId::new(14.0, family.clone()), c))
                    .collect()
            });
            assert!(
                missing.is_empty(),
                "{family:?} lacks glyphs for {missing:?}"
            );
        }
    }

    #[test]
    fn embedded_fonts_install_headlessly() {
        let ctx = egui::Context::default();
        install_embedded(&ctx);
        ctx.run_ui(Default::default(), |ui| {
            ui.label("QuakeNeko 震央");
        })
        .drop_without_applying_deltas();
    }
}
