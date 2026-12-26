//! Bundled assets the pipeline needs: the travel-time catalogue
//! (`assets/traveltime`: its manifest and gzip data files, read from a
//! directory by `qn_pipeline::models::ModelRegistry`; its global tables also
//! straight from the binary, [`global_travel_times`]), the station list and
//! the PhaseNet model.
//!
//! They are embedded in the binary (the catalogue's files as `build.rs`
//! finds them in its manifest). [`assets_dir`] writes the embedded copies
//! under the given directory, or under the temporary directory when none is
//! given, the catalogue under [`TRAVELTIME_DIR`] in its own layout, still
//! compressed. Files already there with the right size are kept.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use qn_magnitude::GfStore;
use qn_velocity::{BundledModel, GlobalTravelTimes, Kind};

include!(concat!(env!("OUT_DIR"), "/traveltime_assets.rs"));

/// Where the travel-time catalogue goes in the assets directory.
pub const TRAVELTIME_DIR: &str = "traveltime";

const GF_STORE_FILENAME: &str = "gf_taiwan_reg.bin.zst";
/// The report's regular face (body text): Noto Sans CJK TC Regular, subset
/// to Big5 level 1 (`assets/fonts/README.md`).
const REPORT_REGULAR_FONT_FILES: &[&str] = &["NotoSansCJKtc-Regular-subset.otf"];
/// The report's bold faces (titles, headline numbers), in fallback order.
const REPORT_BOLD_FONT_FILES: &[&str] = &["mplus-2p-bold.ttf", "NotoSansTC-Black-subset.ttf"];
static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();
static GF_STORE_CACHE: OnceLock<Option<Arc<GfStore>>> = OnceLock::new();
static REPORT_FONTS_CACHE: OnceLock<Result<Arc<qn_report::Fonts>, String>> = OnceLock::new();
/// Parsed global tables, by catalogue id (`None`: did not parse).
type TableCache = Mutex<HashMap<&'static str, Option<Arc<GlobalTravelTimes>>>>;
static TABLE_CACHE: OnceLock<TableCache> = OnceLock::new();

/// Registers the packaged application resource directory (called by the Tauri shell).
pub fn register_resource_dir(dir: PathBuf) {
    let _ = RESOURCE_DIR.set(dir);
}

/// Resolves the Taiwan regional Green's-function store path (`gf_taiwan_reg.bin.zst`).
pub fn gf_store_path(data_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("QN_GF_STORE") {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(res) = RESOURCE_DIR.get() {
        for candidate in [
            res.join(GF_STORE_FILENAME),
            res.join("gf").join(GF_STORE_FILENAME),
        ] {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(base) = data_dir {
        let p = base.join("gf").join(GF_STORE_FILENAME);
        if p.is_file() {
            return Some(p);
        }
    }
    // Dev / workspace fallback (never embedded into the binary).
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/gf")
        .join(GF_STORE_FILENAME);
    if dev.is_file() {
        return Some(dev);
    }
    None
}

/// Lazily loads and caches the Taiwan regional Green's-function store for CMT (`Mw*`).
pub fn load_gf_store(data_dir: Option<&Path>) -> Option<Arc<GfStore>> {
    GF_STORE_CACHE
        .get_or_init(|| {
            let path = gf_store_path(data_dir)?;
            match GfStore::load(&path) {
                Ok(store) => {
                    log::info!(
                        "cmt: loaded Green's-function store {} ({} depths × {} dists)",
                        path.display(),
                        store.n_depth,
                        store.n_dist
                    );
                    Some(Arc::new(store))
                }
                Err(err) => {
                    log::warn!("cmt: failed to load {}: {err}", path.display());
                    None
                }
            }
        })
        .clone()
}

/// Lazily loads and caches the fonts of the report image: the regular face
/// for body text and the bold faces for titles.
pub fn load_report_fonts(data_dir: Option<&Path>) -> Result<Arc<qn_report::Fonts>, String> {
    REPORT_FONTS_CACHE
        .get_or_init(|| {
            let mut dirs: Vec<PathBuf> = Vec::new();
            if let Some(res) = RESOURCE_DIR.get() {
                dirs.push(res.join("fonts"));
                dirs.push(res.clone());
            }
            if let Some(base) = data_dir {
                dirs.push(base.join("fonts"));
            }
            dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));

            let load = |names: &[&str]| -> Vec<Vec<u8>> {
                let mut loaded: Vec<Vec<u8>> = Vec::new();
                for name in names {
                    for dir in &dirs {
                        let p = dir.join(name);
                        if p.is_file()
                            && let Ok(bytes) = std::fs::read(&p)
                        {
                            log::info!("report: loaded font {}", p.display());
                            loaded.push(bytes);
                            break;
                        }
                    }
                }
                loaded
            };
            let regular = load(REPORT_REGULAR_FONT_FILES);
            let mut bold = load(REPORT_BOLD_FONT_FILES);
            if bold.is_empty() {
                // OS fallback fonts if bundled fonts are missing.
                for sys in [
                    "/System/Library/Fonts/PingFang.ttc",
                    "/System/Library/Fonts/Helvetica.ttc",
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
                    "C:\\Windows\\Fonts\\msjhbd.ttc",
                    "C:\\Windows\\Fonts\\arialbd.ttf",
                ] {
                    if let Ok(bytes) = std::fs::read(sys) {
                        bold.push(bytes);
                    }
                }
            }
            qn_report::Fonts::with_weights(regular, bold).map(Arc::new)
        })
        .clone()
}

/// The PhaseNet ETHZ 100 Hz ONNX export.
pub const PHASENET_ONNX: &[u8] = include_bytes!("../../../assets/models/phasenet_ethz_100hz.onnx");

/// The GDMS (Taiwan) station list, `network,station,lat,lon,elevation_m`.
pub const GDMS_STATIONS_CSV: &str = include_str!("../../../assets/stations/GDMSstations.csv");

/// The first-arrival table of the catalogue model `model` (a
/// [`Kind::Table`] model: the monitor's teleseismic sentinel reads IASP91,
/// [`qn_velocity::Role::Teleseism`]), decompressed and parsed from the
/// embedded copy once; `None` (logged) if it does not parse.
pub fn global_travel_times(model: BundledModel) -> Option<Arc<GlobalTravelTimes>> {
    let mut cache = TABLE_CACHE
        .get_or_init(TableCache::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    cache
        .entry(model.id())
        .or_insert_with(|| match embedded_table(model) {
            Ok(t) => Some(Arc::new(t)),
            Err(err) => {
                log::warn!("{} unavailable: {err}", model.name());
                None
            }
        })
        .clone()
}

fn embedded_table(model: BundledModel) -> Result<GlobalTravelTimes, String> {
    if model.kind() != Kind::Table {
        return Err(format!(
            "{} is a {} model, not a table",
            model.name(),
            model.kind()
        ));
    }
    let entry = model.entry();
    let text = embedded_text(&entry.file)?;
    let profile = match &entry.profile {
        Some(file) => Some((embedded_text(file)?, file.as_str())),
        None => None,
    };
    let profile = profile.as_ref().map(|(t, o)| (t.as_str(), *o));
    entry
        .parse_table(&text, &entry.file, profile)
        .map_err(|e| e.to_string())
}

/// The decompressed text of the embedded catalogue file `file`.
fn embedded_text(file: &str) -> Result<String, String> {
    let (_, gz) = TRAVELTIME
        .iter()
        .find(|(rel, _)| *rel == file)
        .ok_or_else(|| format!("{file} is not embedded"))?;
    let bytes = qn_velocity::gz::decompress(gz).map_err(|e| format!("{file}: {e}"))?;
    String::from_utf8(bytes).map_err(|e| format!("{file}: {e}"))
}

/// The other embedded files, by path under the assets directory.
const EMBEDDED: &[(&str, &[u8])] = &[(
    "stations/GDMSstations.csv",
    include_bytes!("../../../assets/stations/GDMSstations.csv"),
)];

/// Every embedded file, by path under the assets directory: the travel-time
/// catalogue's under [`TRAVELTIME_DIR`], then the rest.
fn embedded() -> impl Iterator<Item = (PathBuf, &'static [u8])> {
    let catalogue = TRAVELTIME
        .iter()
        .map(|&(rel, bytes)| (Path::new(TRAVELTIME_DIR).join(rel), bytes));
    let rest = EMBEDDED
        .iter()
        .map(|&(rel, bytes)| (PathBuf::from(rel), bytes));
    catalogue.chain(rest)
}

/// Whether `dir` holds every file the pipeline reads.
pub fn is_assets_dir(dir: &Path) -> bool {
    embedded().all(|(rel, _)| dir.join(rel).is_file())
}

/// Writes the embedded assets under `dir` (files already there with the right size are
/// kept).
pub fn extract_to(dir: &Path) -> std::io::Result<()> {
    for (rel, bytes) in embedded() {
        let p = dir.join(rel);
        if std::fs::metadata(&p).is_ok_and(|m| m.len() == bytes.len() as u64) {
            continue;
        }
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, bytes)?;
    }
    Ok(())
}

/// The assets directory: embedded copies extracted under `base`, or under the
/// temporary directory when `base` is `None`.
pub fn assets_dir(base: Option<&Path>) -> PathBuf {
    let root = base
        .map(Path::to_path_buf)
        .unwrap_or_else(std::env::temp_dir);
    let dir = root.join(format!("assets-{}", env!("CARGO_PKG_VERSION")));
    if let Err(err) = extract_to(&dir) {
        eprintln!(
            "cannot extract the bundled assets to {}: {err}",
            dir.display()
        );
    }
    dir
}

#[cfg(test)]
mod tests {
    use qn_pipeline::models::{ModelChoice, ModelRegistry};
    use qn_velocity::{Catalog, Role, Scope};

    use super::*;

    #[test]
    fn source_tree_assets_are_found_and_extraction_works() {
        assert!(PHASENET_ONNX.len() > 100_000);
        assert!(GDMS_STATIONS_CSV.lines().count() > 100);
        for model in
            BundledModel::all().filter(|m| m.scope() == Scope::Global && m.kind() == Kind::Table)
        {
            let tt = global_travel_times(model).expect("the global table parses");
            assert_eq!(tt.name(), model.name());
            assert_eq!((tt.max_delta_deg(), tt.max_depth_km()), (100.0, 700.0));
            assert!(Arc::ptr_eq(&tt, &global_travel_times(model).unwrap()));
        }
        let teleseism = BundledModel::with_role(Role::Teleseism);
        assert_eq!(global_travel_times(teleseism).unwrap().name(), "IASP91");
        let not_a_table = BundledModel::with_role(Role::Default);
        assert!(global_travel_times(not_a_table).is_none());
        assert!(global_travel_times(BundledModel::with_role(Role::DepthPhases)).is_none());
        assert!(is_assets_dir(&assets_dir(None)));
        let dir = std::env::temp_dir().join(format!("qn-assets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!is_assets_dir(&dir));
        extract_to(&dir).unwrap();
        assert!(is_assets_dir(&dir));
        extract_to(&dir).unwrap(); // idempotent
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Every file the catalogue names is embedded and extracted in the
    /// catalogue's layout, still compressed, and every model loads from the
    /// extracted copy as from the source tree.
    #[test]
    fn the_catalogue_is_embedded_and_extracted_whole() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/traveltime");
        let catalog = Catalog::bundled();
        let embedded: Vec<&str> = TRAVELTIME.iter().map(|(rel, _)| *rel).collect();
        let mut want = vec!["catalog.toml"];
        want.extend(catalog.files());
        assert_eq!(embedded, want);
        for (rel, bytes) in TRAVELTIME {
            assert_eq!(*bytes, std::fs::read(source.join(rel)).unwrap(), "{rel}");
        }
        let dir = std::env::temp_dir().join(format!("qn-assets-catalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        extract_to(&dir).unwrap();
        let extracted = dir.join(TRAVELTIME_DIR);
        assert_eq!(Catalog::load(&extracted).unwrap(), *catalog);
        let gz = std::fs::read(extracted.join("regional/taiwan/tw_ps_h14.bin.gz")).unwrap();
        assert!(qn_velocity::gz::is_gzip(&gz));
        let (here, there) = (ModelRegistry::new(&source), ModelRegistry::new(&extracted));
        for model in BundledModel::locatable() {
            let choice = ModelChoice::new(model).with_terms(true);
            let (a, b) = (
                here.resolve(&choice).unwrap(),
                there.resolve(&choice).unwrap(),
            );
            assert_eq!(a.name(), b.name());
            assert_eq!(a.layered, b.layered);
            assert_eq!(a.validity, b.validity);
        }
        for model in BundledModel::all().filter(|m| m.kind() == Kind::Table) {
            assert_eq!(
                *there.table(model).unwrap(),
                *global_travel_times(model).unwrap()
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
