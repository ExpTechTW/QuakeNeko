//! The ExpTech basemap: one MVT tile (`global`, `city`, `town` layers) cut into
//! land fills and county/township outlines. A port of TREM-Lite native's
//! `tessellate::tessellate`, byte-for-byte (pinned against its golden).

use rayon::prelude::*;

use crate::mvt::{self, GeomType};
use crate::tessellate::{self, BaseLines, Cap, FillVertex, LineVertex, Span};

/// Highest zoom the basemap source has tiles for; deeper zooms overscale z9.
pub const MAX_ZOOM: u8 = 9;
/// Tile URL template.
pub const URL: &str = "https://static.lb.exptech.dev/api/v1/map/tiles/{z}/{x}/{y}.pbf";

/// One basemap tile cut into triangles.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct BaseMesh {
    /// Tile extent (usually 4096).
    pub extent: u32,
    /// Fill vertices (town fills carry the town code).
    pub fill_vertices: Vec<FillVertex>,
    /// Fill indices.
    pub fill_indices: Vec<u32>,
    /// The `global` layer's fill.
    pub global: Span,
    /// The `city` (county) layer's fill.
    pub city: Span,
    /// The `town` layer's fill.
    pub town: Span,
    /// Outline vertices.
    pub line_vertices: Vec<LineVertex>,
    /// Outline indices.
    pub line_indices: Vec<u32>,
    /// Township outlines.
    pub town_line: Span,
    /// County outlines.
    pub city_line: Span,
}

impl BaseMesh {
    /// Bytes the mesh takes on the GPU.
    pub fn gpu_bytes(&self) -> u64 {
        (self.fill_vertices.len() * std::mem::size_of::<FillVertex>()
            + self.fill_indices.len() * 4
            + self.line_vertices.len() * std::mem::size_of::<LineVertex>()
            + self.line_indices.len() * 4) as u64
    }

    /// Append `part`, cut on its own from index 0, as if it had been cut onto the end.
    fn append(&mut self, part: BaseMesh) {
        let fill_base = self.fill_vertices.len() as u32;
        self.fill_vertices.extend(part.fill_vertices);
        self.fill_indices
            .extend(part.fill_indices.into_iter().map(|i| i + fill_base));
        let line_base = self.line_vertices.len() as u32;
        self.line_vertices.extend(part.line_vertices);
        self.line_indices
            .extend(part.line_indices.into_iter().map(|i| i + line_base));
    }
}

/// Cut every feature of a layer on the workers, then put them together in order: the
/// same bytes as one after another, since each feature's indices only shift by what
/// came before it.
fn cut_features(
    layer: &mvt::Layer<'_>,
    mesh: &mut BaseMesh,
    cut: impl Fn(&mvt::Feature, &mut BaseMesh) + Sync,
) {
    let parts: Vec<BaseMesh> = layer
        .features
        .par_iter()
        .map(|feature| {
            let mut part = BaseMesh::default();
            cut(feature, &mut part);
            part
        })
        .collect();
    for part in parts {
        mesh.append(part);
    }
}

fn fill_layer(layer: &mvt::Layer<'_>, mesh: &mut BaseMesh, use_code: bool) -> Span {
    let start = mesh.fill_indices.len();
    let code_key = layer.key("CODE");
    cut_features(layer, mesh, |feature, mesh| {
        if feature.kind != GeomType::Polygon {
            return;
        }
        let code = if use_code {
            layer
                .get(feature, code_key)
                .and_then(|v| v.as_f64())
                .map_or(0, |c| c.clamp(0.0, f64::from(u16::MAX)) as u16)
        } else {
            0
        };
        tessellate::fill_rings(
            &feature.parts,
            code,
            &mut mesh.fill_vertices,
            &mut mesh.fill_indices,
        );
    });
    Span::since(start, &mesh.fill_indices)
}

fn line_layer(layer: &mvt::Layer<'_>, extent: i16, mesh: &mut BaseMesh) -> Span {
    let start = mesh.line_indices.len();
    let on_edge = tessellate::on_tile_edge(extent);
    cut_features(layer, mesh, |feature, mesh| {
        if feature.kind == GeomType::Point {
            return;
        }
        let closed = feature.kind == GeomType::Polygon;
        let mut sink = BaseLines {
            vertices: &mut mesh.line_vertices,
            indices: &mut mesh.line_indices,
        };
        for part in &feature.parts {
            tessellate::stroke(part, closed, Cap::Butt, on_edge, &mut sink);
        }
    });
    Span::since(start, &mesh.line_indices)
}

/// Decode and cut one basemap tile. `None` when the bytes are not a tile.
pub fn tessellate(bytes: &[u8]) -> Option<BaseMesh> {
    let layers = mvt::decode_only(bytes, &|n| matches!(n, "global" | "city" | "town"))?;
    // TREM-Lite takes the first layer's extent, whichever layer it is.
    let mut mesh = BaseMesh {
        extent: layers.first().map_or(4096, |l| l.extent),
        ..BaseMesh::default()
    };
    let find = |name: &str| layers.iter().find(|l| l.name == name);
    if let Some(layer) = find("global") {
        mesh.global = fill_layer(layer, &mut mesh, false);
    }
    if let Some(layer) = find("city") {
        mesh.city = fill_layer(layer, &mut mesh, false);
    }
    if let Some(layer) = find("town") {
        mesh.town = fill_layer(layer, &mut mesh, true);
    }
    let extent = mesh.extent.min(16384) as i16;
    if let Some(layer) = find("town") {
        mesh.town_line = line_layer(layer, extent, &mut mesh);
    }
    if let Some(layer) = find("city") {
        mesh.city_line = line_layer(layer, extent, &mut mesh);
    }
    Some(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_town_gives_two_triangles_and_a_closed_outline() {
        let mesh = tessellate(&mvt::testing::sample_tile()).unwrap();
        assert_eq!(mesh.town.count, 6);
        assert_eq!(mesh.fill_vertices.len(), 4);
        assert!(mesh.fill_vertices.iter().all(|v| v.code == 962));
        assert!(mesh.town_line.count >= 24);
        assert_eq!(mesh.line_vertices.len() % 2, 0);
        assert!(mesh.gpu_bytes() > 0);
    }

    #[test]
    fn garbage_gives_no_mesh() {
        assert!(tessellate(&[0xff, 0xff]).is_none());
    }
}
