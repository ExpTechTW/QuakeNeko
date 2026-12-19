//! Bundled assets the pipeline needs: velocity models (read from a directory by
//! `qn_pipeline::models::ModelRegistry`), the global travel-time tables
//! (IASP91 for the monitor's teleseismic sentinel, AK135 for the desk's
//! global location), and the PhaseNet model.
//!
//! They are embedded in the binary. [`assets_dir`] writes the embedded copies
//! under the given directory, or under the temporary directory when none is
//! given. Files already there with the right size are kept.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use qn_magnitude::GfStore;
use qn_velocity::{GlobalModel, GlobalTravelTimes};

const GF_STORE_FILENAME: &str = "gf_taiwan_reg.bin.zst";
const REPORT_FONT_FILES: &[&str] = &["mplus-2p-bold.ttf", "NotoSansTC-Black.ttf"];
static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();
static GF_STORE_CACHE: OnceLock<Option<Arc<GfStore>>> = OnceLock::new();
static REPORT_FONTS_CACHE: OnceLock<Result<Arc<qn_report::Fonts>, String>> = OnceLock::new();
static IASP91_CACHE: OnceLock<Option<Arc<GlobalTravelTimes>>> = OnceLock::new();
static AK135_CACHE: OnceLock<Option<Arc<GlobalTravelTimes>>> = OnceLock::new();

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

/// Lazily loads and caches the TrueType fonts for pure-Rust headless report rendering.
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

            let mut loaded: Vec<Vec<u8>> = Vec::new();
            for name in REPORT_FONT_FILES {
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
            if loaded.is_empty() {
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
                        loaded.push(bytes);
                    }
                }
            }
            qn_report::Fonts::new(loaded).map(Arc::new)
        })
        .clone()
}

/// The PhaseNet ETHZ 100 Hz ONNX export.
pub const PHASENET_ONNX: &[u8] = include_bytes!("../../../assets/models/phasenet_ethz_100hz.onnx");

/// The GDMS (Taiwan) station list, `network,station,lat,lon,elevation_m`.
pub const GDMS_STATIONS_CSV: &str = include_str!("../../../assets/stations/GDMSstations.csv");

/// IASP91 first-arrival P and S times to 100° (`qn_velocity::GlobalTravelTimes`).
pub const IASP91_TT: &str = include_str!("../../../assets/velocity/iasp91_tt.txt");

/// AK135 first-arrival P and S times to 100° (`qn_velocity::GlobalTravelTimes`).
pub const AK135_TT: &str = include_str!("../../../assets/velocity/ak135_tt.txt");

/// The bundled global table of `model` ([`IASP91_TT`], [`AK135_TT`]),
/// parsed once; `None` (logged) if it does not parse.
pub fn global_travel_times(model: GlobalModel) -> Option<Arc<GlobalTravelTimes>> {
    let (cache, text) = match model {
        GlobalModel::Iasp91 => (&IASP91_CACHE, IASP91_TT),
        GlobalModel::Ak135 => (&AK135_CACHE, AK135_TT),
    };
    cache
        .get_or_init(|| match GlobalTravelTimes::parse(text, model.file_name()) {
            Ok(t) => Some(Arc::new(t)),
            Err(err) => {
                log::warn!("{} unavailable: {err}", model.name());
                None
            }
        })
        .clone()
}

/// Files under `assets/` the registry reads, embedded.
const EMBEDDED: &[(&str, &[u8])] = &[
    (
        "velocity/taiwan_1d.vel",
        include_bytes!("../../../assets/velocity/taiwan_1d.vel"),
    ),
    (
        "velocity/taiwan_h14_1d.vel",
        include_bytes!("../../../assets/velocity/taiwan_h14_1d.vel"),
    ),
    (
        "velocity/swarm_default.txt",
        include_bytes!("../../../assets/velocity/swarm_default.txt"),
    ),
    (
        "velocity/station_terms.csv",
        include_bytes!("../../../assets/velocity/station_terms.csv"),
    ),
    (
        "velocity/tw_ps_h14.bin",
        include_bytes!("../../../assets/velocity/tw_ps_h14.bin"),
    ),
    (
        "velocity/iasp91_tt.txt",
        include_bytes!("../../../assets/velocity/iasp91_tt.txt"),
    ),
    (
        "velocity/ak135_tt.txt",
        include_bytes!("../../../assets/velocity/ak135_tt.txt"),
    ),
    (
        "stations/GDMSstations.csv",
        include_bytes!("../../../assets/stations/GDMSstations.csv"),
    ),
];

/// Whether `dir` holds every file the pipeline reads.
pub fn is_assets_dir(dir: &Path) -> bool {
    EMBEDDED.iter().all(|(rel, _)| dir.join(rel).is_file())
}

/// Writes the embedded assets under `dir` (files already there with the right size are
/// kept).
pub fn extract_to(dir: &Path) -> std::io::Result<()> {
    for (rel, bytes) in EMBEDDED {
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
    use super::*;

    #[test]
    fn source_tree_assets_are_found_and_extraction_works() {
        assert!(PHASENET_ONNX.len() > 100_000);
        assert!(GDMS_STATIONS_CSV.lines().count() > 100);
        for model in GlobalModel::ALL {
            let tt = global_travel_times(model).expect("the global table parses");
            assert_eq!(tt.name(), model.name());
            assert_eq!((tt.max_delta_deg(), tt.max_depth_km()), (100.0, 700.0));
            assert!(Arc::ptr_eq(&tt, &global_travel_times(model).unwrap()));
        }
        assert!(is_assets_dir(&assets_dir(None)));
        let dir = std::env::temp_dir().join(format!("qn-assets-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!is_assets_dir(&dir));
        extract_to(&dir).unwrap();
        assert!(is_assets_dir(&dir));
        extract_to(&dir).unwrap(); // idempotent
        std::fs::remove_dir_all(&dir).ok();
    }
}
