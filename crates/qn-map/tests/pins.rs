//! The map's data, pinned on real tiles: what a tile decodes to, the mesh it is
//! cut into, the hillshade baked from its terrain, and the names a street tile
//! gives.
//!
//! * `trem_lite_parity`: the basemap and DEM on TREM-Lite's own z6 fixtures must
//!   come out byte for byte as TREM-Lite native's golden
//!   (`fixtures/trem_lite_map_tiles.txt`, copied from its `testdata/golden`).
//! * `tiles_decode_cut_and_bake_as_pinned`: the same report over every fixture,
//!   against `fixtures/golden/tiles.txt`. `UPDATE_GOLDEN=1` rewrites it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use qn_map::streets::{self, DrawLayer, SymbolRule};
use qn_map::{basemap, mvt, terrain};
use sha2::{Digest, Sha256};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn tile(dir: &str, z: u8, x: u32, y: u32) -> Option<Vec<u8>> {
    let ext = if dir == "terrain" { "png" } else { "pbf" };
    std::fs::read(fixtures().join(format!("{dir}/{z}/{x}/{y}.{ext}")))
        .ok()
        .filter(|b| !b.is_empty())
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One line of TREM-Lite's `map_tiles.txt` format.
fn basemap_line(z: u8, x: u32, y: u32) -> String {
    let mut out = format!("{z}/{x}/{y}:");
    match tile("basemap", z, x, y) {
        None => out.push_str(" empty"),
        Some(bytes) => {
            let layers = mvt::decode(&bytes).unwrap_or_default();
            for layer in &layers {
                let parts: usize = layer.features.iter().map(|f| f.parts.len()).sum();
                let _ = write!(out, " {}={}/{parts}", layer.name, layer.features.len());
            }
            match basemap::tessellate(&bytes) {
                Some(mesh) => {
                    let _ = write!(
                        out,
                        " | fill {}v {}i line {}v {}i spans {:?} {:?} {:?} {:?} {:?} | {} {} {} {}",
                        mesh.fill_vertices.len(),
                        mesh.fill_indices.len(),
                        mesh.line_vertices.len(),
                        mesh.line_indices.len(),
                        mesh.global,
                        mesh.city,
                        mesh.town,
                        mesh.town_line,
                        mesh.city_line,
                        digest(bytemuck::cast_slice(&mesh.fill_vertices)),
                        digest(bytemuck::cast_slice(&mesh.fill_indices)),
                        digest(bytemuck::cast_slice(&mesh.line_vertices)),
                        digest(bytemuck::cast_slice(&mesh.line_indices)),
                    );
                }
                None => out.push_str(" | no mesh"),
            }
        }
    }
    if let Some(png) = tile("terrain", z, x, y) {
        match terrain::bake_png(&png, u32::from(z), y) {
            Some(baked) => {
                let _ = write!(out, " | dem {} {}", baked.size, digest(&baked.pixels));
            }
            None => out.push_str(" | dem none"),
        }
    }
    out
}

#[test]
fn trem_lite_parity() {
    let golden = std::fs::read_to_string(fixtures().join("trem_lite_map_tiles.txt"))
        .expect("TREM-Lite's golden");
    let tiles = [(52, 27), (52, 28), (53, 27), (53, 28), (54, 27), (54, 28)];
    let ours: Vec<String> = tiles.iter().map(|&(x, y)| basemap_line(6, x, y)).collect();
    let theirs: Vec<&str> = golden.lines().collect();
    assert_eq!(ours.len(), theirs.len());
    for (a, b) in ours.iter().zip(theirs) {
        assert_eq!(a, b, "the basemap/DEM must match TREM-Lite byte for byte");
    }
}

fn streets_line(z: u8, x: u32, y: u32) -> String {
    let mut out = format!("streets {z}/{x}/{y}:");
    let Some(bytes) = tile("streets", z, x, y) else {
        out.push_str(" empty");
        return out;
    };
    let Some(mesh) = streets::tessellate(&bytes) else {
        out.push_str(" no mesh");
        return out;
    };
    let _ = write!(
        out,
        " fill {}v {}i line {}v {}i |",
        mesh.fill_vertices.len(),
        mesh.fill_indices.len(),
        mesh.line_vertices.len(),
        mesh.line_indices.len()
    );
    for layer in DrawLayer::ALL {
        let _ = write!(out, " {layer:?}={}", mesh.span(layer).count);
    }
    out.push_str(" |");
    for rule in SymbolRule::ALL {
        let n = mesh.symbols.iter().filter(|s| s.rule == rule).count();
        let _ = write!(out, " {rule:?}={n}");
    }
    let names: String = mesh
        .symbols
        .iter()
        .map(|s| {
            format!(
                "{:?}:{}:{:.4}:{:.4}:{:.3};",
                s.rule, s.text, s.at.0, s.at.1, s.angle
            )
        })
        .collect();
    let _ = write!(
        out,
        " | {} {} {} {} {}",
        digest(bytemuck::cast_slice(&mesh.fill_vertices)),
        digest(bytemuck::cast_slice(&mesh.fill_indices)),
        digest(bytemuck::cast_slice(&mesh.line_vertices)),
        digest(bytemuck::cast_slice(&mesh.line_indices)),
        digest(names.as_bytes()),
    );
    out
}

#[test]
fn tiles_decode_cut_and_bake_as_pinned() {
    let mut out = String::new();
    for (x, y) in [
        (106, 54),
        (106, 55),
        (106, 56),
        (107, 54),
        (107, 55),
        (107, 56),
    ] {
        out.push_str(&basemap_line(7, x, y));
        out.push('\n');
    }
    for (x, y) in [(428, 219), (428, 220)] {
        out.push_str(&basemap_line(9, x, y));
        out.push('\n');
    }
    for (x, y) in [(6861, 3507), (6863, 3533)] {
        out.push_str(&streets_line(13, x, y));
        out.push('\n');
    }
    let path = fixtures().join("golden/tiles.txt");
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("golden dir");
        std::fs::write(&path, &out).expect("write golden");
        return;
    }
    let golden = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("no {}: run with UPDATE_GOLDEN=1", path.display()));
    for (a, b) in out.lines().zip(golden.lines()) {
        assert_eq!(a, b);
    }
    assert_eq!(out.lines().count(), golden.lines().count());
}

/// Cutting is parallel per feature; the output must not depend on scheduling.
#[test]
fn cutting_twice_gives_the_same_bytes() {
    let bytes = tile("streets", 13, 6861, 3507).expect("fixture");
    let a = streets::tessellate(&bytes).expect("mesh");
    let b = streets::tessellate(&bytes).expect("mesh");
    assert_eq!(a, b);
}
