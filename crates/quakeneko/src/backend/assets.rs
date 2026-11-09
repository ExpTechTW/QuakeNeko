//! The bundled assets the pipeline needs: velocity models (read from a directory by
//! `qn_pipeline::models::ModelRegistry`), the GDMS station list and the PhaseNet model.
//!
//! They are embedded in the binary. [`assets_dir`] prefers a real `assets/` directory
//! (`QN_ASSETS`, next to the executable, or the source tree) and otherwise writes the
//! embedded copies to the cache directory once, so an installed binary needs nothing else.

use std::path::{Path, PathBuf};

/// The PhaseNet ETHZ 100 Hz ONNX export.
pub const PHASENET_ONNX: &[u8] =
    include_bytes!("../../../../assets/models/phasenet_ethz_100hz.onnx");

/// The GDMS (Taiwan) station list, `network,station,lat,lon,elevation_m`.
pub const GDMS_STATIONS_CSV: &str = include_str!("../../../../assets/stations/GDMSstations.csv");

/// Files under `assets/` the registry reads, embedded.
const EMBEDDED: &[(&str, &[u8])] = &[
    (
        "velocity/taiwan_1d.vel",
        include_bytes!("../../../../assets/velocity/taiwan_1d.vel"),
    ),
    (
        "velocity/taiwan_h14_1d.vel",
        include_bytes!("../../../../assets/velocity/taiwan_h14_1d.vel"),
    ),
    (
        "velocity/swarm_default.txt",
        include_bytes!("../../../../assets/velocity/swarm_default.txt"),
    ),
    (
        "velocity/station_terms.csv",
        include_bytes!("../../../../assets/velocity/station_terms.csv"),
    ),
    (
        "velocity/tw_ps_h14.bin",
        include_bytes!("../../../../assets/velocity/tw_ps_h14.bin"),
    ),
    (
        "stations/GDMSstations.csv",
        include_bytes!("../../../../assets/stations/GDMSstations.csv"),
    ),
];

/// Whether `dir` holds every file the pipeline reads.
pub fn is_assets_dir(dir: &Path) -> bool {
    EMBEDDED.iter().all(|(rel, _)| dir.join(rel).is_file())
}

/// Places an `assets/` directory may be: `QN_ASSETS`, next to the executable (and up to
/// three levels above it), and the source tree this binary was built from.
pub fn candidate_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(d) = std::env::var_os("QN_ASSETS") {
        v.push(PathBuf::from(d));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(d) = dir else { break };
            v.push(d.join("assets"));
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets"));
    v
}

/// The platform cache directory for QuakeNeko (`None` if there is no home directory).
pub fn cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("tw", "ExpTech", "QuakeNeko").map(|d| d.cache_dir().into())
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

/// The assets directory: the first [`candidate_dirs`] entry that is complete, else the
/// embedded copies extracted to the cache directory (or the temporary directory).
pub fn assets_dir() -> PathBuf {
    if let Some(d) = candidate_dirs().into_iter().find(|d| is_assets_dir(d)) {
        return d;
    }
    let base = cache_dir().unwrap_or_else(std::env::temp_dir);
    let dir = base.join(format!("assets-{}", env!("CARGO_PKG_VERSION")));
    if let Err(e) = extract_to(&dir) {
        log::error!(
            "cannot extract the bundled assets to {}: {e}",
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
        assert!(is_assets_dir(&assets_dir()));
        let dir = std::env::temp_dir().join(format!("qn-assets-test-{}", std::process::id()));
        assert!(!is_assets_dir(&dir));
        extract_to(&dir).unwrap();
        assert!(is_assets_dir(&dir));
        extract_to(&dir).unwrap(); // idempotent
        std::fs::remove_dir_all(&dir).ok();
    }
}
