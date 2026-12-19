//! Embeds the travel-time catalogue (`assets/traveltime`): its manifest and
//! every file the manifest names, so adding a model to the catalogue needs
//! no change here. Writes `$OUT_DIR/traveltime_assets.rs`, which
//! `src/assets.rs` includes.

use std::fmt::Write as _;
use std::path::PathBuf;

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let dir = manifest_dir.join("../../assets/traveltime");
    println!("cargo:rerun-if-changed={}", dir.display());
    let catalog = dir.join("catalog.toml");
    let text =
        std::fs::read_to_string(&catalog).unwrap_or_else(|e| panic!("{}: {e}", catalog.display()));
    let manifest: toml::Table = text
        .parse()
        .unwrap_or_else(|e| panic!("{}: {e}", catalog.display()));
    let mut files = vec!["catalog.toml".to_owned()];
    let models = manifest.get("model").and_then(|m| m.as_array());
    for model in models.into_iter().flatten() {
        for key in ["file", "profile", "station_terms"] {
            if let Some(file) = model.get(key).and_then(|f| f.as_str())
                && !files.iter().any(|f| f == file)
            {
                files.push(file.to_owned());
            }
        }
    }
    let mut out = String::from(
        "/// The travel-time catalogue: its manifest and every file it names, by\n\
         /// path in `assets/traveltime` (written by `build.rs`).\n\
         pub(crate) const TRAVELTIME: &[(&str, &[u8])] = &[\n",
    );
    for file in &files {
        let path = dir.join(file);
        assert!(
            path.is_file(),
            "{} names {file}, which is missing",
            catalog.display()
        );
        let _ = writeln!(
            out,
            "    ({file:?}, include_bytes!({:?})),",
            path.display().to_string()
        );
    }
    out.push_str("];\n");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets it"));
    std::fs::write(out_dir.join("traveltime_assets.rs"), out).expect("OUT_DIR is writable");
}
