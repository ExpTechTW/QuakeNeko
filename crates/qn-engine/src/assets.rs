//! Bundled assets the pipeline needs: velocity models (read from a directory by
//! `qn_pipeline::models::ModelRegistry`) and the PhaseNet model.
//!
//! They are embedded in the binary. [`assets_dir`] writes the embedded copies
//! under the given directory, or under the temporary directory when none is
//! given. Files already there with the right size are kept.

use std::path::{Path, PathBuf};

/// The PhaseNet ETHZ 100 Hz ONNX export.
pub const PHASENET_ONNX: &[u8] = include_bytes!("../../../assets/models/phasenet_ethz_100hz.onnx");

/// The GDMS (Taiwan) station list, `network,station,lat,lon,elevation_m`.
pub const GDMS_STATIONS_CSV: &str = include_str!("../../../assets/stations/GDMSstations.csv");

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
